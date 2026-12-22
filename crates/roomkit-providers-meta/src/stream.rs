//! Upload and receive independently so a paused microphone cannot hold back a final.
use super::{Duration, MetaSttProvider, audio::Pcm, protocol::Turns};
use futures_util::{
    SinkExt, StreamExt, TryStreamExt,
    stream::{self, BoxStream, SplitSink, SplitStream},
};
use roomkit::{
    ChannelError,
    voice::{AudioChunk, SttProvider, TranscriptionResult, VoiceFuture},
};
use roomkit_providers_client::realtime::{Socket, dial_with_header, send};
use serde_json::{Value, json};
use tokio::time::{Instant, sleep_until, timeout};
use tokio_tungstenite::tungstenite::{Message, protocol::frame::coding::CloseCode};

pub(super) type Audio<'a> = BoxStream<'a, Result<AudioChunk, ChannelError>>;
pub(super) type Results<'a> = BoxStream<'a, Result<TranscriptionResult, ChannelError>>;
pub(super) fn recognize<'a>(p: &'a MetaSttProvider, audio: Audio<'a>) -> Results<'a> {
    stream::once(open(p, audio)).try_flatten().boxed()
}
async fn open<'a>(
    p: &'a MetaSttProvider,
    mut audio: Audio<'a>,
) -> Result<Results<'a>, ChannelError> {
    let first = loop {
        match audio.try_next().await? {
            Some(c) if !c.data.is_empty() => break c,
            Some(c) if !c.is_final => {}
            _ => return Ok(stream::empty().boxed()),
        }
    };
    let pcm = Pcm::new(first.sample_rate)?;
    let socket = timeout(
        Duration::from_secs(p.config.handshake_timeout_s.into()),
        async {
            let mut socket = dial_with_header(&p.config.realtime_url, None, "Meta STT")
                .await
                .map_err(super::MetaSttError::upgrade)?;
            let mut setup = p.config.fields(p.config.mode);
            setup.insert(
                "authorization".into(),
                json!({"accessToken":format!("Bearer {}",p.config.api_key)}),
            );
            let encoding = if pcm.target == 16000 {
                "PCM_16KHZ"
            } else {
                "PCM_24KHZ"
            };
            setup.insert("audioEncoding".into(), encoding.into());
            setup.insert("partialMode".into(), "CUMULATIVE".into());
            setup.insert("emitAudioProgress".into(), false.into());
            send(&mut socket, &Value::Object(setup)).await?;
            loop {
                match socket.next().await.transpose().map_err(socket_error)? {
                    Some(Message::Text(text)) => {
                        let ack: Value = serde_json::from_str(&text)?;
                        if ack.get("sessionId").is_some_and(Value::is_string)
                            && ack.get("type").is_none()
                        {
                            break Ok::<_, ChannelError>(socket);
                        }
                        return Err(super::MetaSttError::response(
                            "Meta STT rejected its handshake",
                            &ack,
                            None,
                        ));
                    }
                    Some(Message::Ping(_)) => socket.flush().await?,
                    Some(Message::Pong(_)) => {}
                    Some(Message::Close(Some(frame))) => {
                        return Err(super::MetaSttError::closed(u16::from(frame.code)));
                    }
                    None | Some(Message::Close(None)) => {
                        return Err(super::MetaSttError::disconnected());
                    }
                    _ => return Err("Meta STT closed before acknowledging the handshake".into()),
                }
            }
        },
    )
    .await??;
    let (tx, rx) = socket.split();
    let audio = stream::once(async { Ok(first) }).chain(audio).boxed();
    let sender = Box::pin(upload(tx, audio, pcm));
    let state = Session {
        rx,
        sender: Some(sender),
        source_error: None,
        diarized: p.supports_diarization(),
        turns: Turns::default(),
        drain_timeout: Duration::from_secs(p.config.timeout_s.into()),
        deadline: None,
    };
    Ok(stream::try_unfold(state, Session::next).boxed())
}
struct Session<'a> {
    rx: SplitStream<Socket>,
    sender: Option<VoiceFuture<'a, Option<ChannelError>>>,
    source_error: Option<ChannelError>,
    diarized: bool,
    turns: Turns,
    drain_timeout: Duration,
    deadline: Option<Instant>,
}
impl Session<'_> {
    async fn next(mut self) -> Result<Option<(TranscriptionResult, Self)>, ChannelError> {
        loop {
            let frame = if let Some(send) = self.sender.as_mut() {
                tokio::select! {
                    finished = send => {
                        self.source_error = finished?;
                        self.sender = None;
                        self.deadline = Some(Instant::now() + self.drain_timeout);
                        continue;
                    },
                    frame=self.rx.next()=>frame,
                }
            } else {
                tokio::time::timeout_at(
                    self.deadline.ok_or("missing Meta drain deadline")?,
                    self.rx.next(),
                )
                .await?
            };
            match frame.transpose().map_err(socket_error)? {
                Some(Message::Text(text)) => {
                    if let Some(r) = self
                        .turns
                        .read(&serde_json::from_str(&text)?, self.diarized)?
                    {
                        return Ok(Some((r, self)));
                    }
                }
                Some(Message::Close(Some(close))) if close.code == CloseCode::Normal => {
                    return self.source_error.map_or(Ok(None), Err);
                }
                Some(Message::Close(Some(close))) => {
                    return Err(super::MetaSttError::closed(u16::from(close.code)));
                }
                Some(Message::Close(None)) | None => {
                    return Err(super::MetaSttError::disconnected());
                }
                Some(Message::Ping(_) | Message::Pong(_) | Message::Frame(_)) => {}
                Some(Message::Binary(_)) => return Err("Meta STT expected a JSON event".into()),
            }
        }
    }
}
async fn upload(
    mut tx: SplitSink<Socket, Message>,
    mut audio: Audio<'_>,
    mut pcm: Pcm,
) -> Result<Option<ChannelError>, ChannelError> {
    // Virtual time allows a three-second burst, refilled at twice real time.
    let burst = Duration::from_millis(1500);
    let mut due = Instant::now();
    let block = usize::try_from(pcm.target)? * 2 / 10;
    let mut source_error = None;
    while let Some(item) = audio.next().await {
        let c = match item {
            Ok(chunk) => chunk,
            Err(error) => {
                source_error = Some(error);
                break;
            }
        };
        let final_ = c.is_final;
        if !c.data.is_empty() {
            let bytes = pcm.push(c)?;
            for part in bytes.chunks(block) {
                let micros = u64::try_from(part.len())? * 250_000 / u64::from(pcm.target);
                due = due.max(Instant::now()) + Duration::from_micros(micros);
                sleep_until(due - burst).await;
                tx.send(Message::binary(part.to_vec()))
                    .await
                    .map_err(socket_error)?;
            }
        }
        if final_ {
            break;
        }
    }
    let tail = pcm.flush();
    if !tail.is_empty() {
        tx.send(Message::Binary(tail)).await.map_err(socket_error)?;
    }
    tx.send(Message::text(r#"{"type":"endStream"}"#))
        .await
        .map_err(socket_error)?;
    Ok(source_error)
}

fn socket_error(error: tokio_tungstenite::tungstenite::Error) -> ChannelError {
    use tokio_tungstenite::tungstenite::{Error, error::ProtocolError};
    if matches!(
        error,
        Error::ConnectionClosed
            | Error::AlreadyClosed
            | Error::Io(_)
            | Error::Protocol(ProtocolError::ResetWithoutClosingHandshake)
    ) {
        super::MetaSttError::disconnected()
    } else {
        error.into()
    }
}

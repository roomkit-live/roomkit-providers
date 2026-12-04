//! Feed audio and read hypotheses concurrently until Deepgram drains `CloseStream`.
use super::{DeepgramSttProvider, audio::Pcm, transcript};
use futures_util::{
    SinkExt, StreamExt, TryStreamExt,
    stream::{self, BoxStream},
};
use roomkit::{
    ChannelError,
    voice::{AudioChunk, SttProvider, TranscriptionResult},
};
use roomkit_providers_client::realtime::{Socket, dial};
use serde_json::Value;
use tokio_tungstenite::tungstenite::Message;

type Audio<'a> = BoxStream<'a, Result<AudioChunk, ChannelError>>;
type Results<'a> = BoxStream<'a, Result<TranscriptionResult, ChannelError>>;

pub(super) fn recognize<'a>(
    provider: &'a DeepgramSttProvider,
    mut audio: Audio<'a>,
    language: Option<&'a str>,
) -> Results<'a> {
    stream::once(async move {
        let Some(first) = first_samples(&mut audio).await? else {
            return Ok::<Results<'_>, ChannelError>(stream::empty().boxed());
        };
        let pcm = Pcm::chunk(&first)?;
        let url = provider
            .config
            .stream_url(&provider.streaming_url, language, pcm);
        let auth = format!("Token {}", provider.config.api_key);
        let mut socket = dial(url.as_str(), "authorization", &auth, "Deepgram").await?;
        let ended = first.is_final;
        send_audio(&mut socket, first).await?;
        if ended {
            close_input(&mut socket).await?;
        }
        let state = Session {
            socket,
            audio,
            pcm,
            ended,
            diarize: provider.supports_diarization(),
        };
        Ok(stream::try_unfold(state, Session::next_result).boxed())
    })
    .try_flatten()
    .boxed()
}

async fn first_samples(audio: &mut Audio<'_>) -> Result<Option<AudioChunk>, ChannelError> {
    while let Some(chunk) = audio.try_next().await? {
        if !chunk.data.is_empty() {
            return Ok(Some(chunk));
        }
        if chunk.is_final {
            break;
        }
    }
    Ok(None)
}

async fn close_input(socket: &mut Socket) -> Result<(), ChannelError> {
    socket
        .send(Message::text(r#"{"type":"CloseStream"}"#))
        .await?;
    Ok(())
}

async fn send_audio(socket: &mut Socket, chunk: AudioChunk) -> Result<(), ChannelError> {
    if !chunk.data.is_empty() {
        socket.send(Message::Binary(chunk.data)).await?;
    }
    Ok(())
}

struct Session<'a> {
    socket: Socket,
    audio: Audio<'a>,
    pcm: Pcm,
    ended: bool,
    diarize: bool,
}

impl Session<'_> {
    async fn next_result(mut self) -> Result<Option<(TranscriptionResult, Self)>, ChannelError> {
        loop {
            tokio::select! {
                message = self.socket.next() => {
                    let Some(message) = message.transpose()? else { return Ok(None); };
                    match message {
                        Message::Close(Some(frame)) if !matches!(u16::from(frame.code), 1000 | 1001) => {
                            return Err(format!("Deepgram closed the stream with code {}", frame.code).into());
                        }
                        Message::Close(_) => return Ok(None),
                        Message::Text(text) => {
                            if let Some(result) = decode(&text, self.diarize)? {
                                return Ok(Some((result, self)));
                            }
                        }
                        Message::Ping(_) => self.socket.flush().await?,
                        Message::Binary(_) | Message::Pong(_) | Message::Frame(_) => {}
                    }
                }
                next = self.audio.next(), if !self.ended => {
                    match next.transpose()? {
                        Some(chunk) => {
                            if !chunk.data.is_empty() && Pcm::chunk(&chunk)? != self.pcm {
                                return Err("Deepgram STT requires a fixed sample format per stream".into());
                            }
                            self.ended = chunk.is_final;
                            send_audio(&mut self.socket, chunk).await?;
                        }
                        None => self.ended = true,
                    }
                    if self.ended { close_input(&mut self.socket).await?; }
                }
            }
        }
    }
}

fn decode(text: &str, diarize: bool) -> Result<Option<TranscriptionResult>, ChannelError> {
    let message: Value = serde_json::from_str(text)?;
    match message.get("type").and_then(Value::as_str) {
        Some("Results") => Ok(transcript::read(
            message.get("channel").unwrap_or(&Value::Null),
            message
                .get("is_final")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            false,
            diarize,
        )),
        Some("Error") => Err(format!(
            "Deepgram stream error: {}",
            message
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("unknown error")
        )
        .into()),
        _ => Ok(None),
    }
}

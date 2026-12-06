use super::{Audio, Words};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt, TryStreamExt, stream};
use roomkit::{
    ChannelError,
    voice::{AudioChunk, TranscriptionResult},
};
use roomkit_providers_client::realtime::{Socket, dial_with_header, send};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::{Instant, sleep_until, timeout};
use tokio_tungstenite::tungstenite::Message;

const MAX_TRANSCRIPT_BYTES: usize = 1024 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) async fn open<'a>(
    endpoint: &reqwest::Url,
    model: &str,
    mut audio: Audio<'a>,
    language: Option<&str>,
) -> Result<Words<'a>, ChannelError> {
    let first = loop {
        match audio.try_next().await? {
            Some(c) if !c.data.is_empty() => break c,
            None => return Ok(stream::empty().boxed()),
            Some(c) if c.is_final => return Ok(stream::empty().boxed()),
            Some(_) => {}
        }
    };
    validate(&first, first.sample_rate)?;
    let socket = timeout(
        IO_TIMEOUT,
        configure(endpoint, model, first.sample_rate, language),
    )
    .await
    .map_err(|_| "llama.cpp transcription setup timed out")??;
    let mut session = Session {
        socket,
        rate: first.sample_rate,
        audio,
        deadline: None,
        partial: String::new(),
        done: false,
    };
    session.feed(Some(first)).await?;
    Ok(stream::try_unfold(session, Session::next).boxed())
}

async fn configure(
    endpoint: &reqwest::Url,
    model: &str,
    rate: u32,
    language: Option<&str>,
) -> Result<Socket, ChannelError> {
    let mut socket = dial_with_header(endpoint.as_str(), None, "llama.cpp").await?;
    if field(&receive(&mut socket).await?, "type") != Some("session.created") {
        return Err("expected a llama.cpp transcription session".into());
    }
    let transcription = match language {
        Some(lang) => json!({"model":model, "language":lang}),
        None => json!({"model": model}),
    };
    let input = json!({"format":{"type":"audio/pcm","rate":rate},"transcription":transcription});
    send(&mut socket, &json!({"type":"session.update","session":{"type":"transcription","audio":{"input":input}}})).await?;
    let ack = receive(&mut socket).await?;
    if field(&ack, "type") != Some("session.updated")
        || ack
            .pointer("/session/audio/input/format/rate")
            .and_then(Value::as_u64)
            != Some(u64::from(rate))
    {
        return Err("llama.cpp did not accept the requested input sample rate".into());
    }
    if ack
        .pointer("/session/audio/input/transcription/model")
        .and_then(Value::as_str)
        != Some(model)
    {
        return Err("llama.cpp did not select the requested transcription model alias".into());
    }
    if let Some(lang) = language
        && ack
            .pointer("/session/audio/input/transcription/language")
            .and_then(Value::as_str)
            != Some(lang)
    {
        return Err("this llama.cpp ASR model uses automatic language detection".into());
    }
    Ok(socket)
}

fn field<'a>(event: &'a Value, name: &str) -> Option<&'a str> {
    event.get(name)?.as_str()
}

fn validate(chunk: &AudioChunk, rate: u32) -> Result<(), ChannelError> {
    if chunk.channels != 1
        || chunk.sample_rate != rate
        || !(8_000..=192_000).contains(&rate)
        || !matches!(chunk.format.as_str(), "pcm" | "pcm_s16le")
        || !chunk.data.len().is_multiple_of(2)
    {
        return Err(
            "llama.cpp STT expects mono PCM16 at one sample rate (8000 to 192000 Hz)".into(),
        );
    }
    Ok(())
}

async fn receive(socket: &mut Socket) -> Result<Value, ChannelError> {
    loop {
        match socket.next().await.transpose()? {
            Some(Message::Text(text)) => {
                let event: Value = serde_json::from_str(&text)?;
                if matches!(
                    field(&event, "type"),
                    Some("error" | "conversation.item.input_audio_transcription.failed")
                ) {
                    return Err(
                        "llama.cpp rejected transcription; check the model and server log".into(),
                    );
                }
                return Ok(event);
            }
            Some(Message::Ping(_)) => socket.flush().await?,
            Some(Message::Pong(_)) => {}
            _ => {
                return Err(
                    "llama.cpp closed or sent invalid data before the final transcript".into(),
                );
            }
        }
    }
}

struct Session<'a> {
    socket: Socket,
    rate: u32,
    audio: Audio<'a>,
    deadline: Option<Instant>,
    partial: String,
    done: bool,
}

impl Session<'_> {
    async fn feed(&mut self, chunk: Option<AudioChunk>) -> Result<(), ChannelError> {
        if let Some(c) = chunk {
            if !c.data.is_empty() {
                validate(&c, self.rate)?;
                for block in c.data.chunks(32 * 1024) {
                    send(
                        &mut self.socket,
                        &json!({"type":"input_audio_buffer.append","audio":STANDARD.encode(block)}),
                    )
                    .await?;
                }
            }
            if !c.is_final {
                return Ok(());
            }
        }
        send(
            &mut self.socket,
            &json!({"type":"input_audio_buffer.commit","final":true}),
        )
        .await?;
        self.deadline = Some(Instant::now() + IO_TIMEOUT);
        Ok(())
    }

    async fn next(mut self) -> Result<Option<(TranscriptionResult, Self)>, ChannelError> {
        while !self.done {
            let event = if let Some(deadline) = self.deadline {
                tokio::select! {
                    event = receive(&mut self.socket) => event?,
                    () = sleep_until(deadline) => return Err("llama.cpp final transcript timed out".into()),
                }
            } else {
                tokio::select! {
                    event = receive(&mut self.socket) => event?,
                    chunk = self.audio.try_next() => { self.feed(chunk?).await?; continue; }
                }
            };
            match field(&event, "type") {
                Some("conversation.item.input_audio_transcription.delta") => {
                    let delta =
                        field(&event, "delta").ok_or("invalid llama.cpp transcript delta")?;
                    if self.partial.len().saturating_add(delta.len()) > MAX_TRANSCRIPT_BYTES {
                        return Err("llama.cpp transcript exceeds 1 MiB".into());
                    }
                    self.partial.push_str(delta);
                    let mut words = TranscriptionResult::new(self.partial.clone());
                    words.is_final = false;
                    return Ok(Some((words, self)));
                }
                Some("conversation.item.input_audio_transcription.completed") => {
                    let text =
                        field(&event, "transcript").ok_or("missing final llama.cpp transcript")?;
                    if text.len() > MAX_TRANSCRIPT_BYTES {
                        return Err("llama.cpp transcript exceeds 1 MiB".into());
                    }
                    if self.deadline.is_none() {
                        return Err("llama.cpp ended transcription before input closed".into());
                    }
                    self.done = true;
                    return Ok(Some((TranscriptionResult::new(text), self)));
                }
                _ => {}
            }
        }
        Ok(None)
    }
}

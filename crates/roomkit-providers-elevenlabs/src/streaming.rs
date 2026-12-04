//! Send the model's text verbatim and play audio on the same connection.
//! The server chooses its prosody buffer. Flushing each token would split words.
#[cfg(test)]
mod tests;
mod writer;
use super::{AudioChunk, ChannelError, ElevenLabsTtsProvider, STANDARD};
use base64::Engine;
use bytes::Bytes;
use futures_util::{
    StreamExt, TryStreamExt,
    stream::{self, BoxStream},
};
use roomkit_providers_client::realtime::{Socket, dial, send};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::{Instant, sleep_until, timeout};
use tokio_tungstenite::tungstenite::Message;

#[derive(Clone, Copy)]
pub(super) enum Wire {
    Dialogue,
    Speech,
}

impl Wire {
    pub(super) fn for_model(model: &str) -> Option<Self> {
        if model.starts_with("eleven_v4") {
            Some(Self::Dialogue)
        } else if [
            "eleven_multilingual_v2",
            "eleven_flash_v2",
            "eleven_turbo_v2",
        ]
        .iter()
        .any(|family| model.starts_with(family))
        {
            Some(Self::Speech)
        } else {
            None
        }
    }

    async fn connect(
        self,
        provider: &ElevenLabsTtsProvider,
        voice: &str,
    ) -> Result<Socket, ChannelError> {
        if matches!(voice, "" | "." | "..") {
            return Err("ElevenLabs requires a voice ID".into());
        }
        let config = &provider.config;
        let mut url = provider.base.clone();
        url.set_scheme(if url.scheme() == "https" { "wss" } else { "ws" })
            .map_err(|()| "invalid ElevenLabs WebSocket scheme")?;
        let mut path = url
            .path_segments_mut()
            .map_err(|()| "invalid ElevenLabs endpoint")?;
        path.pop_if_empty();
        let open = match self {
            Self::Dialogue => {
                path.extend(["text-to-dialogue", "stream-input"]);
                json!({"voices": [voice]})
            }
            Self::Speech => {
                path.extend(["text-to-speech", voice, "stream-input"]);
                json!({"text": " ", "voice_settings": config.voice_settings()})
            }
        };
        drop(path);
        url.query_pairs_mut()
            .append_pair("model_id", config.model());
        config.output_params(&mut url);
        let mut socket = timeout(
            Duration::from_secs(10),
            dial(url.as_str(), "xi-api-key", &config.api_key, "ElevenLabs"),
        )
        .await??;
        send(&mut socket, &open).await?;
        Ok(socket)
    }

    fn text(self, text: &str, voice: &str) -> Value {
        match self {
            Self::Dialogue => json!({"inputs": [{"text": text, "voice_id": voice}]}),
            Self::Speech => json!({"text": text}),
        }
    }

    fn keep_alive(self) -> Value {
        match self {
            Self::Dialogue => json!({"keep_alive": true}),
            Self::Speech => json!({"text": " "}),
        }
    }

    fn end(self) -> Value {
        match self {
            Self::Dialogue => json!({"close_socket": true}),
            Self::Speech => json!({"text": ""}),
        }
    }
}

type Text<'a> = BoxStream<'a, Result<String, ChannelError>>;
type Audio<'a> = BoxStream<'a, Result<AudioChunk, ChannelError>>;

pub(super) fn synthesize<'a>(
    provider: &'a ElevenLabsTtsProvider,
    text: Text<'a>,
    voice: &'a str,
) -> Audio<'a> {
    stream::once(async move {
        let wire = Wire::for_model(provider.config.model())
            .filter(|_| provider.config.stream_input)
            .ok_or_else(|| {
                roomkit::ClassedError::new(
                    "NotImplementedError",
                    std::io::Error::new(
                        std::io::ErrorKind::Unsupported,
                        "ElevenLabs streaming input is disabled or unavailable for this model",
                    ),
                )
            })?;
        let (sink, socket) = wire.connect(provider, voice).await?.split();
        let session = Session {
            socket,
            text,
            wire,
            writer: writer::Writer::start(sink, wire, voice.to_owned()),
            writer_done: false,
            ended: false,
            final_seen: false,
            deadline: Instant::now() + DRAIN_TIMEOUT,
        };
        Ok::<_, ChannelError>(stream::try_unfold(
            Some(session),
            move |session| async move {
                let Some(mut session) = session else {
                    return Ok(None);
                };
                match session.next_audio().await? {
                    Some(data) => Ok(Some((provider.chunk(data, false), Some(session)))),
                    None => Ok(Some((provider.chunk(Bytes::new(), true), None))),
                }
            },
        ))
    })
    .try_flatten()
    .boxed()
}

const DRAIN_TIMEOUT: Duration = Duration::from_secs(60);

struct Session<'a> {
    socket: stream::SplitStream<Socket>,
    text: Text<'a>,
    wire: Wire,
    writer: writer::Writer,
    writer_done: bool,
    ended: bool,
    final_seen: bool,
    deadline: Instant,
}

impl Session<'_> {
    async fn next_audio(&mut self) -> Result<Option<Bytes>, ChannelError> {
        while !self.final_seen {
            tokio::select! {
                frame = self.socket.next() => match frame.transpose()? {
                    Some(Message::Text(data)) => {
                        if let Some(audio) = self.decode(&data)? { return Ok(Some(audio)); }
                    }
                    None | Some(Message::Close(_)) => return Err("ElevenLabs closed before final audio".into()),
                    _ => {}
                },
                text = self.text.try_next(), if !self.ended => {
                    let text = text?;
                    if text.as_ref().is_some_and(String::is_empty) { continue; }
                    self.ended = text.is_none();
                    self.writer.submit(text).await?;
                    if self.ended { self.deadline = Instant::now() + DRAIN_TIMEOUT; }
                }
                result = &mut self.writer.task, if !self.writer_done => {
                    result??;
                    self.writer_done = true;
                }
                () = sleep_until(self.deadline), if self.ended => {
                    return Err("timed out draining ElevenLabs audio".into());
                }
            }
        }
        Ok(None)
    }

    fn decode(&mut self, data: &str) -> Result<Option<Bytes>, ChannelError> {
        let event: Value = serde_json::from_str(data)?;
        if event.get("error").is_some_and(|e| !e.is_null()) {
            return Err("ElevenLabs refused the streaming synthesis request".into());
        }
        let final_key = match self.wire {
            Wire::Speech => "isFinal",
            Wire::Dialogue => "is_final",
        };
        self.final_seen = event.get(final_key).and_then(Value::as_bool) == Some(true);
        if self.final_seen && !self.ended {
            return Err("ElevenLabs finalized audio before the text ended".into());
        }
        if self.ended {
            self.deadline = Instant::now() + DRAIN_TIMEOUT;
        }
        event
            .get("audio")
            .and_then(Value::as_str)
            .filter(|data| !data.is_empty())
            .map(|audio| Ok(Bytes::from(STANDARD.decode(audio)?)))
            .transpose()
    }
}

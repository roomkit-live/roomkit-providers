//! Both input paths use revised hypotheses. Each one replaces the previous text.
use crate::{Audio, Result, Results, RimeSTTConfig, RimeSTTError, audio};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{
    SinkExt, StreamExt, TryStreamExt,
    future::BoxFuture,
    stream::{self, SplitSink, SplitStream},
};
use roomkit::voice::TranscriptionResult;
use roomkit_providers_client::realtime::{Socket, dial, send};
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;
use tokio::{
    sync::watch,
    time::{Instant, timeout_at},
};
use tokio_tungstenite::tungstenite::Message;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Event {
    Started {},
    Hypothesis {
        #[serde(default)]
        text: String,
    },
    Done {
        #[serde(default)]
        text: String,
        language: Option<Language>,
    },
    Cancelled {},
    Error {
        kind: String,
        #[serde(rename = "requestId")]
        request_id: Option<String>,
    },
}
#[derive(Deserialize)]
struct Language {
    tag: String,
}

fn refusal(kind: &str, request_id: Option<String>) -> RimeSTTError {
    // Only machine-readable service identifiers cross the error boundary.
    let kind = match kind {
        "invalid_input" => "invalid_input",
        "resource_exhausted" => "resource_exhausted",
        "timeout" => "timeout",
        "unavailable" => "unavailable",
        "cancelled" => "cancelled",
        "internal" => "internal",
        _ => "protocol",
    };
    let request_id = request_id.filter(|id| {
        !id.is_empty()
            && id.len() <= 128
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    });
    RimeSTTError { kind, request_id }
}

async fn read(input: &mut SplitStream<Socket>) -> Result<Event> {
    loop {
        let bytes = match input.next().await {
            Some(Ok(msg @ (Message::Text(_) | Message::Binary(_)))) => msg.into_data(),
            Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => continue,
            _ => return Err(RimeSTTError::new("incomplete").into()),
        };
        let event = serde_json::from_slice(&bytes).map_err(|_| RimeSTTError::new("protocol"))?;
        return match event {
            Event::Error { kind, request_id } => Err(refusal(&kind, request_id).into()),
            Event::Cancelled {} => Err(RimeSTTError::new("cancelled").into()),
            other @ (Event::Started {} | Event::Hypothesis { .. } | Event::Done { .. }) => {
                Ok(other)
            }
        };
    }
}

async fn connect(
    cfg: &RimeSTTConfig,
    language: Option<&str>,
) -> Result<(SplitSink<Socket, Message>, SplitStream<Socket>)> {
    #[derive(serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Start<'a> {
        #[serde(skip_serializing_if = "Option::is_none")]
        language: Option<&'static str>,
        mode: String,
        context_terms: &'a [String],
        output_contract: &'static str,
    }
    let start = Start {
        language: cfg.language_for(language)?,
        mode: format!("TRANSCRIPTION_MODE_{}", cfg.mode.to_ascii_uppercase()),
        context_terms: &cfg.context_terms,
        output_contract: "STREAMING_OUTPUT_CONTRACT_REVISED_HYPOTHESES",
    };
    // The service defaults to JSON text frames when no subprotocol is offered.
    let mut ws = dial(
        &cfg.websocket_url,
        "authorization",
        &format!("Bearer {}", cfg.api_key),
        "Rime",
    )
    .await?;
    send(&mut ws, &json!({"start": start})).await?;
    let (sink, mut input) = ws.split();
    if !matches!(read(&mut input).await?, Event::Started {}) {
        return Err(RimeSTTError::new("protocol").into());
    }
    Ok((sink, input))
}

async fn upload(mut sink: SplitSink<Socket, Message>, mut audio: Audio<'_>) -> Result<()> {
    let mut remaining = audio::LIMIT;
    while let Some(chunk) = audio.try_next().await? {
        let end = chunk.is_final;
        let pcm = audio::convert(chunk, remaining)?;
        remaining -= pcm.len();
        for part in pcm.chunks(3200) {
            let msg = json!({"audio": STANDARD.encode(part)});
            sink.send(Message::text(msg.to_string())).await?;
        }
        if end {
            break;
        }
    }
    sink.send(Message::text(r#"{"end":{}}"#)).await?;
    Ok(())
}

struct Session<'a> {
    upload: BoxFuture<'a, Result<()>>,
    input: SplitStream<Socket>,
    stop: watch::Receiver<bool>,
    deadline: Instant,
    final_wait: Duration,
    sent: bool,
    finished: bool,
}

impl Session<'_> {
    async fn event(&mut self) -> Result<Event> {
        loop {
            tokio::select! {
                biased;
                _ = self.stop.changed() => return Err(RimeSTTError::new("cancelled").into()),
                () = tokio::time::sleep_until(self.deadline) => return Err(RimeSTTError::new("timeout").into()),
                sent = &mut self.upload, if !self.sent => {
                    sent?;
                    self.sent = true;
                    self.deadline = self.deadline.min(Instant::now() + self.final_wait);
                }
                incoming = read(&mut self.input) => return incoming,
            }
        }
    }

    async fn next(mut self) -> Result<Option<(TranscriptionResult, Self)>> {
        if self.finished {
            return Ok(None);
        }
        let result = match self.event().await? {
            Event::Hypothesis { text } => {
                let mut part = TranscriptionResult::new(text);
                part.is_final = false;
                part
            }
            Event::Done { text, language } if self.sent => {
                self.finished = true;
                let mut result = TranscriptionResult::new(text);
                result.language = language.map(|language| language.tag);
                result
            }
            Event::Started {} | Event::Done { .. } | Event::Error { .. } | Event::Cancelled {} => {
                return Err(RimeSTTError::new("protocol").into());
            }
        };
        Ok(Some((result, self)))
    }
}

pub(super) fn recognize<'a>(
    cfg: &'a RimeSTTConfig,
    audio: Audio<'a>,
    language: Option<&'a str>,
    mut stop: watch::Receiver<bool>,
) -> Results<'a> {
    stream::once(async move {
        if *stop.borrow() {
            return Err::<Results<'_>, roomkit::ChannelError>(
                RimeSTTError::new("cancelled").into(),
            );
        }
        let deadline = Instant::now() + Duration::from_secs_f64(cfg.timeout_s);
        let open_by = deadline.min(Instant::now() + Duration::from_secs_f64(cfg.connect_timeout_s));
        let (sink, input) = tokio::select! {
            _ = stop.changed() => return Err(RimeSTTError::new("cancelled").into()),
            result = timeout_at(open_by, connect(cfg, language)) => result??,
        };
        let session = Session {
            upload: Box::pin(upload(sink, audio)),
            input,
            stop,
            deadline,
            final_wait: Duration::from_secs_f64(cfg.final_timeout_s),
            sent: false,
            finished: false,
        };
        Ok(stream::try_unfold(session, Session::next).boxed())
    })
    .try_flatten()
    .boxed()
}

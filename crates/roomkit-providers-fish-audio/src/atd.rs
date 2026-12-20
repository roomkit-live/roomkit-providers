//! One local Realtime1-Mini-ATD connection per call. Send and receive concurrently.
use crate::Result;
use bytes::Bytes;
use futures_util::{
    SinkExt, StreamExt, TryStreamExt,
    stream::{SplitSink, SplitStream},
};
use roomkit::voice::pipeline::TurnDecision;
use roomkit_providers_client::realtime::{Socket, dial_with_header};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::time::Duration;
use tokio::{sync::Mutex, time::timeout};
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;

/// A change in turn ownership, in audio order.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// Interrupt the current response.
    TurnStart {
        /// Position on the caller's audio clock.
        start_ms: u64,
        /// How the detector identified the start.
        how: String,
    },
    /// Draft a response without playing it.
    Eager,
    /// Discard a speculative draft.
    Resumed,
    /// Release a response for playback.
    TurnEnd {
        /// Endpoint source, including derived and timeout decisions.
        trigger: String,
    },
    /// The sidecar rolled its acoustic context.
    ContextReset {
        /// Why the context changed.
        reason: String,
        /// Number of ticks held in the previous context.
        ctx_ticks: u64,
    },
}

/// One 320 ms decision. Keep sending silence and the next 15 ms of lookahead.
#[derive(Debug, Deserialize, Serialize)]
pub struct Tick {
    /// Index from zero within this call.
    pub k: u64,
    /// End time in the caller's sample clock.
    pub end_ms: u64,
    /// Token after the detector's smoothing rules.
    pub token: String,
    /// Probability of an eager or complete endpoint.
    pub p_eot: f64,
    /// Probability of caller speech.
    pub p_speak: f64,
    /// Transitions within this tick.
    pub events: Vec<Event>,
}

impl Tick {
    /// Only a committed end releases speech. A speculative endpoint may be revoked.
    pub fn decision(&self) -> TurnDecision {
        let mut decision = TurnDecision::new(false);
        for event in &self.events {
            match event {
                Event::TurnEnd { trigger } => {
                    decision.is_complete = true;
                    decision.reason = Some(trigger.clone());
                }
                Event::TurnStart { .. } | Event::Resumed | Event::Eager => {
                    decision = TurnDecision::new(false);
                }
                Event::ContextReset { .. } => {}
            }
        }
        decision
    }
}

/// A loopback connection to the open-weight turn detector.
pub struct FishAtd {
    input: Mutex<SplitSink<Socket, Message>>,
    output: Mutex<SplitStream<Socket>>,
    closed: CancellationToken,
}
impl std::fmt::Debug for FishAtd {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FishAtd(..)")
    }
}

impl FishAtd {
    /// Open the loopback sidecar on its configured port (normally 9300).
    /// # Errors
    /// The sidecar is unreachable, at capacity or refused the handshake.
    pub async fn connect(port: u16) -> Result<Self> {
        let url = format!("ws://127.0.0.1:{port}/v1/atd/session?sr=16000");
        let (input, output) = timeout(
            Duration::from_secs(10),
            dial_with_header(&url, None, "Fish ATD"),
        )
        .await??
        .split();
        Ok(Self {
            input: Mutex::new(input),
            output: Mutex::new(output),
            closed: CancellationToken::new(),
        })
    }

    async fn write(&self, message: Message) -> Result<()> {
        let mut input = self.input.lock().await;
        if self.closed.is_cancelled() {
            return Err("Fish ATD session closed".into());
        }
        timeout(Duration::from_secs(10), input.send(message)).await??;
        Ok(())
    }

    /// Send continuous, unnormalized 16 kHz mono PCM16 little endian, including silence.
    /// # Errors
    /// Incomplete PCM samples or a failed write.
    pub async fn audio(&self, pcm: Bytes) -> Result<()> {
        if pcm.is_empty() || !pcm.len().is_multiple_of(2) {
            return Err("expected complete PCM16 samples".into());
        }
        self.write(Message::Binary(pcm)).await
    }

    /// Signal an actual start, stop or interruption of assistant playback.
    /// # Errors
    /// The connection closed or stalled.
    pub async fn playing(&self, value: bool) -> Result<()> {
        self.write(Message::text(
            json!({"type":"playing","value":value}).to_string(),
        ))
        .await
    }

    /// Read independently of frame submission. Local shutdown ends the stream.
    /// # Errors
    /// Malformed replies, sidecar errors or unplanned disconnects.
    pub async fn next_tick(&self) -> Result<Option<Tick>> {
        let mut output = self.output.lock().await;
        loop {
            let Some(frame) = self.closed.run_until_cancelled(output.try_next()).await else {
                return Ok(None);
            };
            match frame? {
                Some(Message::Text(text)) => {
                    #[derive(Deserialize)]
                    #[serde(tag = "type", rename_all = "snake_case")]
                    enum Reply {
                        Tick(Tick),
                        Error,
                    }
                    match serde_json::from_str(&text)? {
                        Reply::Tick(t) => return Ok(Some(t)),
                        Reply::Error => return Err("Fish ATD sidecar rejected the session".into()),
                    }
                }
                Some(Message::Ping(_) | Message::Pong(_)) => {}
                Some(Message::Close(_)) | None if self.closed.is_cancelled() => return Ok(None),
                Some(Message::Close(_)) | None => return Err("Fish ATD disconnected".into()),
                Some(Message::Binary(_) | Message::Frame(_)) => {
                    return Err("unexpected Fish ATD message".into());
                }
            }
        }
    }

    /// Release the sidecar slot and stop any pending reader.
    /// # Errors
    /// Failed to send a close frame.
    pub async fn close(&self) -> Result<()> {
        let mut input = self.input.lock().await;
        if !self.closed.is_cancelled() {
            self.closed.cancel();
            timeout(Duration::from_secs(3), input.close()).await??;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn waiting_for_a_tick_never_blocks_audio_or_close() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let mut ws = tokio_tungstenite::accept_async(listener.accept().await.unwrap().0)
                .await
                .unwrap();
            let flag = ws.try_next().await.unwrap().unwrap().into_text().unwrap();
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&flag).unwrap(),
                json!({"type":"playing","value":true})
            );
            assert_eq!(
                ws.try_next().await.unwrap().unwrap(),
                Message::binary(vec![0; 10720])
            );
            for (k, event) in [
                json!({"type":"eager"}),
                json!({"type":"resumed"}),
                json!({"type":"turn_end","trigger":"model"}),
            ]
            .into_iter()
            .enumerate()
            {
                let v = json!({"type":"tick","k":k,"end_ms":(k+1)*320,"token":event["type"],"p_eot":0.9,"p_speak":0.1,"events":[event]});
                ws.send(Message::text(v.to_string())).await.unwrap();
            }
            assert!(matches!(
                ws.try_next().await.unwrap(),
                Some(Message::Close(_))
            ));
        });
        let session = FishAtd::connect(port).await.unwrap();
        assert!(session.audio(Bytes::from_static(&[1])).await.is_err());
        timeout(Duration::from_secs(4), async {
            let reader = async {
                for expected in [false, false, true] {
                    assert_eq!(
                        session
                            .next_tick()
                            .await
                            .unwrap()
                            .unwrap()
                            .decision()
                            .is_complete,
                        expected
                    );
                }
            };
            let writer = async {
                session.playing(true).await.unwrap();
                session.audio(vec![0; 10720].into()).await.unwrap();
            };
            tokio::join!(reader, writer);
            let (end, closed) = tokio::join!(session.next_tick(), session.close());
            closed.unwrap();
            assert!(end.unwrap().is_none());
            server.await.unwrap();
        })
        .await
        .unwrap();
    }
}

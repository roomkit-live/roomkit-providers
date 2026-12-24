//! A live render owns its WebSocket. Drop cancels both directions.
use super::{FishAudioTTSProvider, LABEL, Result, text::Pieces};
use futures_util::{SinkExt, StreamExt, TryStreamExt, stream};
use roomkit::{ChannelError, voice::AudioChunk};
use roomkit_providers_client::realtime::{Socket, UpgradeRefusal, dial_with_headers};
use roomkit_providers_speech::{Audio, duplex::Text, finish_audio, synthesis::failure};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;

impl FishAudioTTSProvider {
    pub(super) fn live<'a>(&'a self, input: Text<'a>, voice: Option<&'a str>) -> Audio<'a> {
        let audio = stream::once(async move {
            let key = format!("Bearer {}", self.config.api_key);
            let headers = [
                ("authorization", key.as_str()),
                ("model", self.config.model.as_str()),
                ("user-agent", "roomkit"),
            ];
            let socket = timeout(
                self.connect,
                dial_with_headers(&self.config.ws_url, &headers, None, LABEL),
            )
            .await
            .map_err(|_| failure(LABEL, None, true))?
            .map_err(|e| handshake(&e))?;
            let mut session = Session {
                provider: self,
                socket,
                input: Some(input),
                carry: None,
                pieces: Pieces::default(),
            };
            session
                .send(json!({"event":"start","request":self.request("",json!(voice))}))
                .await?;
            Ok::<_, ChannelError>(stream::try_unfold(session, Session::next))
        })
        .try_flatten()
        .boxed();
        finish_audio(audio, self.config.sample_rate)
    }
}

fn handshake(err: &ChannelError) -> ChannelError {
    if let Some(rejection) = err.downcast_ref::<UpgradeRefusal>() {
        let code = rejection.status;
        failure(
            LABEL,
            Some(code.as_u16()),
            code.is_server_error() || code.as_u16() == 429,
        )
    } else {
        failure(LABEL, None, true)
    }
}

struct Session<'a> {
    provider: &'a FishAudioTTSProvider,
    socket: Socket,
    input: Option<Text<'a>>,
    carry: Option<u8>,
    pieces: Pieces,
}
#[derive(Deserialize)]
struct Reply<'a> {
    event: &'a str,
    audio: Option<&'a [u8]>,
    reason: Option<&'a str>,
}
impl Session<'_> {
    async fn send(&mut self, event: Value) -> Result<()> {
        let msg = rmp_serde::to_vec_named(&event)?;
        timeout(
            self.provider.timeout,
            self.socket.send(Message::Binary(msg.into())),
        )
        .await
        .map_err(|_| failure(LABEL, None, true))?
        .map_err(|_| "Fish Audio closed before the end of the audio".into())
    }
    async fn feed(&mut self, part: Option<String>) -> Result<()> {
        if let Some(words) = self.pieces.feed(&self.provider.rules, part.as_deref()) {
            self.send(json!({"event":"text","text":words})).await?;
            self.send(json!({"event":"flush"})).await?;
        }
        if part.is_none() {
            self.input = None;
            self.send(json!({"event":"stop"})).await?;
        }
        Ok(())
    }
    async fn next(mut self) -> Result<Option<(AudioChunk, Self)>> {
        loop {
            let frame = if let Some(input) = self.input.as_mut() {
                tokio::select! {
                    event=self.socket.next()=>event,
                    part=input.try_next()=>{self.feed(part?).await?;continue;}
                }
            } else {
                timeout(self.provider.timeout, self.socket.next())
                    .await
                    .map_err(|_| failure(LABEL, None, true))?
            };
            match frame {
                Some(Ok(Message::Binary(packet))) => {
                    let reply: Reply<'_> =
                        rmp_serde::from_slice(&packet).map_err(|_| "invalid Fish Audio reply")?;
                    match reply.event {
                        "finish" if reply.reason == Some("error") => {
                            return Err("Fish Audio finished the audio with an error".into());
                        }
                        "finish" => return Ok(None),
                        "audio" => {
                            let mut data = Vec::new();
                            data.extend(self.carry.take());
                            data.extend_from_slice(reply.audio.ok_or("missing Fish Audio data")?);
                            if data.len() % 2 != 0 {
                                self.carry = data.pop();
                            }
                            if !data.is_empty() {
                                let mut frame = AudioChunk::new(data.into());
                                frame.sample_rate = self.provider.config.sample_rate;
                                return Ok(Some((frame, self)));
                            }
                        }
                        _ => {}
                    }
                }
                Some(Ok(
                    Message::Ping(_) | Message::Pong(_) | Message::Frame(_) | Message::Text(_),
                )) => {}
                _ => return Err("Fish Audio closed before the end of the audio".into()),
            }
        }
    }
}

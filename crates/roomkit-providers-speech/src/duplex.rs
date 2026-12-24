//! Independent text input and audio output on one JSON speech socket.
use crate::{Audio, synthesis::failure};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{
    StreamExt, TryStreamExt,
    stream::{self, BoxStream},
};
use roomkit::{ChannelError, voice::AudioChunk};
use roomkit_providers_client::realtime::{Socket, UpgradeRefusal, dial_with_protocol, send};
use serde_json::Value;
use std::time::Duration;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;

type Result<T> = std::result::Result<T, ChannelError>;
/// An optional text stream ends with a protocol-specific completion message.
pub type Text<'a> = BoxStream<'a, Result<String>>;

/// # Errors
/// Reports a failed handshake with its HTTP status when available.
pub async fn connect(
    url: &str,
    key: &str,
    protocol: Option<&'static str>,
    label: &str,
    budget: Duration,
) -> Result<Socket> {
    let auth = format!("Bearer {key}");
    timeout(
        budget,
        dial_with_protocol(url, Some(("authorization", &auth)), protocol, label),
    )
    .await
    .map_err(|_| failure(label, None, true))?
    .map_err(|err| {
        let code = err
            .downcast_ref::<UpgradeRefusal>()
            .map(|e| e.status.as_u16());
        failure(label, code, code.is_none_or(|s| s == 429 || s >= 500))
    })
}

/// # Errors
/// Rejects malformed events and a close before the service confirms completion.
pub async fn receive(ws: &mut Socket, label: &str) -> Result<Value> {
    loop {
        match ws.next().await {
            Some(Ok(msg @ (Message::Text(_) | Message::Binary(_)))) => {
                return serde_json::from_slice(&msg.into_data())
                    .map_err(|_| failure(label, None, false));
            }
            Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => {}
            _ => return Err(failure(label, None, true)),
        }
    }
}

/// Protocol-specific JSON messages. A terminal event can also carry audio.
pub trait Protocol: Send {
    /// Service label for errors.
    const LABEL: &'static str;
    /// A text delta or the end of input.
    fn input(&self, text: Option<String>) -> Value;
    /// # Errors
    /// Reject a refused call and return a base64 payload and completion flag otherwise.
    fn output<'a>(&self, event: &'a Value) -> Result<(Option<&'a str>, bool)>;
}

struct Session<'a, P> {
    socket: Socket,
    text: Option<Text<'a>>,
    protocol: P,
    carry: Option<u8>,
    done: bool,
    rate: u32,
    format: &'static str,
}

impl<P: Protocol> Session<'_, P> {
    async fn step(&mut self) -> Result<Option<AudioChunk>> {
        let Some(text) = self.text.as_mut() else {
            let event = receive(&mut self.socket, P::LABEL).await?;
            return self.audio(&event);
        };
        tokio::select! {
            event=receive(&mut self.socket,P::LABEL)=>self.audio(&event?),
            delta=text.try_next()=>{
                let delta=delta?;
                if delta.is_none(){ self.text=None; }
                if !delta.as_ref().is_some_and(String::is_empty){
                    send(&mut self.socket,&self.protocol.input(delta)).await.map_err(|_|failure(P::LABEL,None,true))?;
                }
                Ok(None)
            }
        }
    }
    fn audio(&mut self, event: &Value) -> Result<Option<AudioChunk>> {
        let (encoded, done) = self.protocol.output(event)?;
        self.done = done;
        let mut bytes = Vec::new();
        bytes.extend(self.carry.take());
        if let Some(payload) = encoded {
            STANDARD
                .decode_vec(payload, &mut bytes)
                .map_err(|_| failure(P::LABEL, None, false))?;
        }
        if self.format == "pcm_s16le" && !bytes.len().is_multiple_of(2) {
            if done {
                return Err("speech ended with an incomplete PCM sample".into());
            }
            self.carry = bytes.pop();
        }
        Ok((!bytes.is_empty()).then(|| AudioChunk {
            format: self.format.into(),
            sample_rate: self.rate,
            ..AudioChunk::new(bytes.into())
        }))
    }
}

/// Stream audio until the terminal event. Dropping the reader drops both directions.
pub fn exchange<'a, P: Protocol + 'a>(
    socket: Socket,
    text: Option<Text<'a>>,
    protocol: P,
    rate: u32,
    format: &'static str,
) -> Audio<'a> {
    let session = Session {
        socket,
        text,
        protocol,
        rate,
        format,
        carry: None,
        done: false,
    };
    stream::try_unfold(session, |mut session| async move {
        while !session.done {
            if let Some(frame) = session.step().await? {
                return Ok(Some((frame, session)));
            }
        }
        Ok(None)
    })
    .boxed()
}

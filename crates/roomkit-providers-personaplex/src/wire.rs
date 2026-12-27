use super::{Result, codec::Codec};
use bytes::Bytes;
use futures_util::SinkExt;
use roomkit::voice::VoiceSession;
use roomkit_providers_client::realtime::{Event, Protocol, Socket};
use roomkit_realtime::TranscriptionRole::Assistant;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::time::{Instant, sleep_until};
use tokio_tungstenite::tungstenite::Message;

pub(super) enum Action {
    Audio(Bytes),
    Control(u8),
    Ping,
}

pub(super) struct Wire {
    pub(super) codec: Codec,
    pub(super) timeout: Duration,
    pub(super) responding: Arc<AtomicBool>,
    pub(super) deadline: Option<Instant>,
    pub(super) text: String,
}

impl Wire {
    fn activity(&mut self, events: &mut Vec<Event>) {
        if !self.responding.swap(true, Ordering::Relaxed) {
            events.push(Event::Boundary(Assistant, true));
        }
        self.deadline = Some(Instant::now() + self.timeout);
    }
    fn end(&mut self) -> Vec<Event> {
        let mut events = Vec::new();
        self.deadline = None;
        if !self.text.is_empty() {
            events.push(Event::Transcript(
                Assistant,
                std::mem::take(&mut self.text),
                true,
            ));
        }
        if self.responding.swap(false, Ordering::Relaxed) {
            events.push(Event::Boundary(Assistant, false));
        }
        events
    }
    fn audio(&mut self, data: &[u8], events: &mut Vec<Event>) -> Result<()> {
        let pcm = self.codec.decode(data)?;
        if pcm.is_empty() {
            return Ok(());
        }
        // The server streams continuously. Only audio above -50 dBFS opens a turn.
        let energy: u64 = pcm
            .iter()
            .map(|&s| i64::from(s).pow(2).unsigned_abs())
            .sum();
        if energy * 100_000 > (pcm.len() as u64) * (1 << 30) {
            self.activity(events);
        }
        let data: Vec<_> = pcm.into_iter().flat_map(i16::to_le_bytes).collect();
        events.push(Event::Audio(data.into()));
        Ok(())
    }
}
impl Protocol for Wire {
    type Action = Action;
    async fn background(&mut self) -> Vec<Event> {
        let Some(deadline) = self.deadline else {
            return std::future::pending().await;
        };
        sleep_until(deadline).await;
        self.end()
    }
    fn cut(&mut self) -> Vec<Event> {
        self.end()
    }
    fn finish(
        &mut self,
        _: &mut Socket,
        _: &VoiceSession,
    ) -> impl Future<Output = Vec<Event>> + Send {
        std::future::ready(self.end())
    }
    async fn write(&mut self, socket: &mut Socket, action: Action) -> Result<()> {
        let message = match action {
            Action::Audio(bytes) => self.codec.encode(&bytes)?,
            Action::Control(code) => Some(vec![3, code]),
            Action::Ping => Some(vec![6]),
        };
        if let Some(data) = message {
            socket.send(Message::Binary(data.into())).await?;
        }
        Ok(())
    }
    fn receive(&mut self, _: &VoiceSession, message: Message) -> Result<Vec<Event>> {
        let mut events = Vec::new();
        let Message::Binary(data) = message else {
            return Ok(events);
        };
        match &data[..] {
            [1, audio @ ..] => self.audio(audio, &mut events)?,
            [2, token @ ..] => {
                if self.text.len() + token.len() > 65536 {
                    return Err("PersonaPlex caption too long".into());
                }
                self.text.push_str(&String::from_utf8_lossy(token));
                events.push(Event::Transcript(Assistant, self.text.clone(), false));
                self.activity(&mut events);
            }
            [5, ..] => events.push(Event::Error(
                "server_error".into(),
                "PersonaPlex reported an error".into(),
            )),
            _ => {}
        }
        Ok(events)
    }
}

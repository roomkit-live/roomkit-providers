//! The room's voice channel delivers spoken text as the agent writes it.
use super::timing::ReplyTiming;
use std::{
    io::{self, Write},
    sync::{Arc, Mutex, PoisonError},
};

use futures_util::{
    StreamExt,
    stream::{self, BoxStream},
};
use roomkit::{
    Channel, ChannelError, DeliveryStream, StreamItem, default_inbound_event,
    model::{
        ChannelBinding, ChannelId, ChannelOutput, ChannelType, EventContent, InboundMessage,
        RoomContext, RoomEvent,
    },
};
use tokio::sync::mpsc;

pub(super) type Text<'a> = BoxStream<'a, Result<String, ChannelError>>;

/// Flush each visible delta before queuing it for synthesis.
struct SpokenReply<W: Write> {
    tx: mpsc::Sender<String>,
    terminal: W,
    started: bool,
    timing: Arc<ReplyTiming>,
}

impl<W: Write> SpokenReply<W> {
    async fn send(&mut self, text: String) -> io::Result<bool> {
        if self.tx.is_closed() {
            return Ok(false);
        }
        if !text.is_empty() {
            if !self.started {
                let ms = self.timing.first_text().as_millis();
                write!(self.terminal, "[+{ms} ms] Assistant: ")?;
                self.started = true;
            }
            self.terminal.write_all(text.as_bytes())?;
            self.terminal.flush()?;
        }
        Ok(self.tx.send(text).await.is_ok())
    }
}

impl<W: Write> Drop for SpokenReply<W> {
    fn drop(&mut self) {
        // Cancellation can drop delivery between any two deltas.
        if self.started {
            let _closed_line = writeln!(self.terminal).and_then(|()| self.terminal.flush());
        }
    }
}

#[derive(Clone)]
pub(super) struct VoiceOutput {
    id: ChannelId,
    kind: ChannelType,
    pending: Arc<Mutex<Option<SpokenReply<io::Stdout>>>>,
}

impl VoiceOutput {
    pub(super) fn new(id: ChannelId, kind: ChannelType) -> Self {
        Self {
            id,
            kind,
            pending: Arc::default(),
        }
    }

    pub(super) fn listen(&self, timing: Arc<ReplyTiming>) -> Text<'static> {
        let (tx, rx) = mpsc::channel(16);
        let reply = SpokenReply {
            tx,
            terminal: io::stdout(),
            started: false,
            timing,
        };
        *self.pending.lock().unwrap_or_else(PoisonError::into_inner) = Some(reply);
        stream::unfold(
            rx,
            |mut rx| async move { rx.recv().await.map(|s| (Ok(s), rx)) },
        )
        .boxed()
    }

    pub(super) fn finish(&self) {
        self.take();
    }

    fn take(&self) -> Option<SpokenReply<io::Stdout>> {
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

impl Channel for VoiceOutput {
    fn channel_id(&self) -> ChannelId {
        self.id.clone()
    }
    fn channel_type(&self) -> ChannelType {
        self.kind.clone()
    }
    fn supports_streaming_delivery(&self) -> bool {
        true
    }

    fn handle_inbound(
        &self,
        message: InboundMessage,
        context: RoomContext,
    ) -> impl Future<Output = Result<RoomEvent, ChannelError>> + Send {
        std::future::ready(Ok(default_inbound_event(self, &message, &context)))
    }

    async fn deliver_stream(
        &self,
        mut stream: DeliveryStream,
        _: RoomEvent,
        _: ChannelBinding,
        _: RoomContext,
    ) -> Result<ChannelOutput, ChannelError> {
        if let Some(mut reply) = self.take() {
            loop {
                let item = tokio::select! {
                    () = reply.tx.closed() => break,
                    next = stream.next() => next.transpose()?,
                };
                match item {
                    None => break,
                    Some(StreamItem::Text(text)) if !text.is_empty() => {
                        if !reply.send(text).await? {
                            break;
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(ChannelOutput::empty())
    }

    async fn deliver(
        &self,
        event: RoomEvent,
        _: ChannelBinding,
        _: RoomContext,
    ) -> Result<ChannelOutput, ChannelError> {
        if let EventContent::Text(text) = event.content
            && let Some(mut reply) = self.take()
        {
            reply.send(text.body).await?;
        }
        Ok(ChannelOutput::empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;

    #[tokio::test]
    async fn fragments_are_visible_before_playback_and_a_cut_ends_the_line() -> io::Result<()> {
        let (tx, mut rx) = mpsc::channel(1);
        let mut output = Vec::new();
        let mut reply = SpokenReply {
            tx,
            terminal: io::BufWriter::new(&mut output),
            timing: Arc::new(ReplyTiming::new()),
            started: false,
        };
        assert!(reply.send("Hel".into()).await?);
        let prefix = format!(
            "[+{} ms] Assistant: ",
            reply.timing.first_text().as_millis()
        );
        assert_eq!(
            reply.terminal.get_ref().as_slice(),
            format!("{prefix}Hel").as_bytes()
        );
        assert_eq!(rx.try_recv().unwrap(), "Hel");
        assert!(reply.send("lo!".into()).await?);
        assert_eq!(
            reply.terminal.get_ref().as_slice(),
            format!("{prefix}Hello!").as_bytes()
        );
        // Synthesis is still holding the previous fragment in its queue.
        assert!(reply.send(" More".into()).now_or_never().is_none());
        assert_eq!(
            reply.terminal.get_ref().as_slice(),
            format!("{prefix}Hello! More").as_bytes()
        );
        assert_eq!(rx.try_recv().unwrap(), "lo!");
        drop(rx);
        assert!(!reply.send(" Never spoken.".into()).await?);
        drop(reply);
        assert_eq!(output, format!("{prefix}Hello! More\n").as_bytes());
        Ok(())
    }
}

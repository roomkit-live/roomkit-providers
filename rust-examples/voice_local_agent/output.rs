//! The room's voice channel delivers spoken text as the agent writes it.
use std::sync::{Arc, Mutex, PoisonError};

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

#[derive(Clone)]
pub(super) struct VoiceOutput {
    id: ChannelId,
    pending: Arc<Mutex<Option<mpsc::Sender<String>>>>,
}

impl VoiceOutput {
    pub(super) fn new(id: ChannelId) -> Self {
        Self {
            id,
            pending: Arc::default(),
        }
    }

    pub(super) fn listen(&self) -> Text<'static> {
        let (tx, rx) = mpsc::channel(16);
        *self.pending.lock().unwrap_or_else(PoisonError::into_inner) = Some(tx);
        stream::unfold(
            rx,
            |mut rx| async move { rx.recv().await.map(|s| (Ok(s), rx)) },
        )
        .boxed()
    }

    pub(super) fn finish(&self) {
        self.take();
    }

    fn take(&self) -> Option<mpsc::Sender<String>> {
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
        ChannelType::VOICE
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
        if let Some(tx) = self.take() {
            loop {
                let item = tokio::select! {
                    () = tx.closed() => break,
                    next = stream.next() => next.transpose()?,
                };
                match item {
                    None => break,
                    Some(StreamItem::Text(text)) if !text.is_empty() => {
                        if tx.send(text).await.is_err() {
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
            && let Some(tx) = self.take()
        {
            drop(tx.send(text.body).await);
        }
        Ok(ChannelOutput::empty())
    }
}

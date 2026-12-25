//! A linked session may opt into text before login. The SDK drains pending
//! messages during startup, before `wait_for_session_ready` returns.
//!
//! This module wires the queues to one linked client. The inbox filters SDK
//! deliveries, the outbox waits for message acknowledgements, and chat
//! activity has an independent queue so typing and read receipts never wait
//! for a message.
mod activity;
mod buttons;
mod context;
mod inbox;
mod interaction;
mod media;
mod outbox;
mod session;
mod voice;

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, OnceLock, Weak},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot};
use tokio_util::sync::CancellationToken;
use whatsapp_rust::{
    async_channel::{self, Receiver, Sender},
    prelude::Client,
};

use crate::{Error, Worker, ready_for};
use activity::{Received, Typing};
pub use buttons::ButtonAction;
use buttons::Cards;
pub use context::GroupContext;
use context::{GroupReplies, Quotes};
pub use inbox::{IncomingText, TextOptions};
use interaction::ActivePoll;
pub use media::PendingMedia;
pub(super) use outbox::Request;

type Outcome = (&'static str, Option<String>);

/// A submitted text or chat state awaiting its result.
#[derive(Debug)]
pub struct PendingText {
    result: Mutex<oneshot::Receiver<Outcome>>,
    typing_route: Option<Arc<OnceLock<&'static str>>>,
}

impl PendingText {
    fn channel(
        typing_route: Option<Arc<OnceLock<&'static str>>>,
    ) -> (oneshot::Sender<Outcome>, Self) {
        let (result, rx) = oneshot::channel();
        (
            result,
            Self {
                result: Mutex::new(rx),
                typing_route,
            },
        )
    }

    /// Take the result and optional message ID once available.
    pub fn poll(&self) -> Option<Outcome> {
        match self
            .result
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .try_recv()
        {
            Ok(result) => Some(result),
            Err(oneshot::error::TryRecvError::Empty) => None,
            Err(oneshot::error::TryRecvError::Closed) => Some(("unconfirmed", None)),
        }
    }

    /// Cancel pending work without retrying an in-flight send.
    pub fn cancel(&self) {
        self.result
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .close();
    }

    /// Address family used by a typing update, without any recipient identifier.
    pub fn typing_route(&self) -> Option<&'static str> {
        self.typing_route.as_ref()?.get().copied()
    }
}

// Shared state of the SDK event handler. Install it before login so the
// first batch can be received while the session is still starting.
pub(super) struct Inbox {
    offers: Arc<crate::incoming::Offers>,
    line_slot: Arc<Semaphore>,
    client: Arc<OnceLock<Weak<Client>>>,
    options: TextOptions,
    incoming: Sender<IncomingText>,
    sent: Mutex<VecDeque<String>>,
    group_replies: GroupReplies,
    poll: ActivePoll,
    cards: Cards,
}

pub(super) struct Endpoint {
    pub(super) offers: Arc<crate::incoming::Offers>,
    groups: bool,
    quotes: Quotes,
    private_media: Quotes,
    private_texts: Quotes,
    received: Received,
    downloads: Sender<media::Request>,
    self_chat: bool,
    client: Arc<OnceLock<Weak<Client>>>,
    incoming: Receiver<IncomingText>,
    requests: Sender<Request>,
    typing: Sender<Typing>,
    line_slot: Arc<Semaphore>,
    lines: Sender<(Worker, OwnedSemaphorePermit)>,
}

pub(super) struct Service {
    pub(super) inbox: Arc<Inbox>,
    requests: Receiver<Request>,
    downloads: Receiver<media::Request>,
    typing: Receiver<Typing>,
    lines: Receiver<(Worker, OwnedSemaphorePermit)>,
}

pub(super) fn open(options: TextOptions) -> (Endpoint, Service) {
    let (tx, incoming) = async_channel::bounded(256);
    let (requests, rx) = async_channel::bounded(8);
    let (downloads, attachments) = async_channel::bounded(4);
    let (typing, states) = async_channel::bounded(8);
    let (lines, calls) = async_channel::bounded(1);
    let offers = Arc::new(crate::incoming::Offers::default());
    let line_slot = Arc::new(Semaphore::new(1));
    let client = Arc::new(OnceLock::new());
    (
        Endpoint {
            groups: options.groups,
            quotes: Quotes::default(),
            private_media: Quotes::default(),
            private_texts: Quotes::default(),
            received: Received::default(),
            downloads,
            self_chat: options.self_chat,
            client: Arc::clone(&client),
            incoming,
            requests,
            typing,
            offers: Arc::clone(&offers),
            line_slot: Arc::clone(&line_slot),
            lines,
        },
        Service {
            inbox: Arc::new(Inbox {
                offers,
                line_slot,
                client,
                options,
                incoming: tx,
                sent: Mutex::default(),
                group_replies: GroupReplies::default(),
                poll: ActivePoll::default(),
                cards: Cards::default(),
            }),
            requests: rx,
            downloads: attachments,
            typing: states,
            lines: calls,
        },
    )
}

impl Endpoint {
    pub(super) fn line_busy(&self) -> bool {
        self.line_slot.available_permits() == 0
    }

    pub(super) fn lend(&self, worker: Worker) -> Result<(), Error> {
        // Keep the linked-device exclusion for callers. A second approval
        // must not turn into a delayed dial when the first call ends.
        let permit = Arc::clone(&self.line_slot)
            .try_acquire_owned()
            .map_err(|_| Error::Unavailable("WhatsApp line in use"))?;
        self.lines
            .try_send((worker, permit))
            .map_err(|_| Error::Unavailable("WhatsApp line unavailable"))
    }

    pub(super) fn ready(&self, account: &str) -> bool {
        self.client
            .get()
            .and_then(Weak::upgrade)
            .is_some_and(|client| ready_for(&client, account))
    }
}

impl Service {
    pub(super) fn register(&self, client: &Arc<Client>) {
        drop(self.inbox.client.set(Arc::downgrade(client)));
        if self.inbox.options.delivery_receipts {
            // Set before login so the first batch is reported too.
            client.set_force_active_delivery_receipts(true);
        }
    }

    pub(super) async fn run(&self, client: &Arc<Client>, account: &str, stop: &CancellationToken) {
        // A typing update must never wait for an unrelated message's ACK.
        let send_states = async {
            while let Some(Ok(state)) = stop.run_until_cancelled(self.typing.recv()).await {
                state.dispatch(client, account).await;
            }
        };
        let send_messages = async {
            while let Some(Ok(request)) = stop.run_until_cancelled(self.requests.recv()).await {
                request
                    .dispatch(client, account, stop, Some(&self.inbox))
                    .await;
            }
        };
        // The same linked device can take an approved call or contact lookup
        // without a second login. Those operations keep their own stop token.
        let serve_lines = async {
            while let Some(Ok((mut line, _permit))) =
                stop.run_until_cancelled(self.lines.recv()).await
            {
                let cancel = line.stop.clone();
                let result = {
                    let task =
                        line.use_line(Arc::clone(client), account, &cancel, Some(&self.inbox));
                    tokio::pin!(task);
                    tokio::select! {
                        result = &mut task => result,
                        () = stop.cancelled() => {
                            cancel.cancel();
                            task.await
                        }
                    }
                };
                crate::status::finish(&line.status, result);
            }
        };
        let download = async {
            while let Ok(request) = self.downloads.recv().await {
                request.run(client, account).await;
            }
        };
        tokio::join!(
            send_messages,
            Box::pin(send_states),
            serve_lines,
            Box::pin(stop.run_until_cancelled(download))
        );
    }
}

#[cfg(test)]
mod tests;

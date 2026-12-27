//! Open the session, dispatch its callbacks and coordinate shutdown.
use super::{Connection, Lifetime, Worker, exchange::converse};
use crate::realtime::{Callbacks, Event, IN_CALLBACK, Protocol, Result, Transport};
use futures_util::FutureExt;
use std::{collections::VecDeque, sync::Arc, time::Duration};
use tokio::sync::{mpsc, oneshot};

impl<A: Send> Worker<A> {
    pub(super) async fn run<D, S: Transport, P: Protocol<S, Action = A>>(
        mut self,
        c: Arc<Connection<A, D>>,
        open: impl Future<Output = Result<(S, Option<String>)>>,
        mut protocol: P,
        callbacks: Arc<Callbacks>,
        ready: oneshot::Sender<Result<()>>,
    ) {
        let _lifetime = Lifetime {
            connection: Arc::clone(&c),
            stopped: self.stopped.clone(),
            done: self.done.clone(),
        };
        let start = tokio::select! {
            _ = self.closing.changed() => Err("connection closed during startup".into()),
            result = tokio::time::timeout(Duration::from_secs(20), open) => match result {
                Ok(connected) => connected,
                Err(elapsed) => Err(elapsed.into()),
            },
        };
        let (mut socket, id) = match start {
            Ok(connected) => connected,
            Err(error) => {
                let _sent = ready.send(Err(error));
                return;
            }
        };
        if let Err(error) = c.activate(id) {
            let _sent = ready.send(Err(error));
        } else if ready.send(Ok(())).is_ok() {
            let exchange = self.exchange(&mut socket, &c, &callbacks, &mut protocol);
            let failure = match std::panic::AssertUnwindSafe(exchange).catch_unwind().await {
                Ok(Ok(())) => None,
                Ok(Err(error)) => Some(("connection_closed", error.to_string())),
                Err(_) => Some((
                    "callback_failed",
                    "a realtime session callback panicked".into(),
                )),
            };
            if let Some((code, message)) = failure {
                // An unwinding callback can bypass the normal drain.
                c.detach();
                if c.end_once() {
                    if let Some((reason, detail)) = protocol.terminal_error() {
                        callbacks.error(&c.session, &reason, &detail);
                    } else {
                        callbacks.error(&c.session, code, &message);
                    }
                }
            } else if *self.closing.borrow() {
                let finish = IN_CALLBACK.scope((), async {
                    for event in protocol.finish(&mut socket, &c.session).await {
                        callbacks.fire(&c.session, event).await;
                    }
                });
                let _finished = tokio::time::timeout(
                    Duration::from_secs(2),
                    std::panic::AssertUnwindSafe(finish).catch_unwind(),
                )
                .await;
            }
        }
        let _closed = tokio::time::timeout(Duration::from_secs(1), socket.shutdown()).await;
    }

    async fn exchange<D, S: Transport>(
        &mut self,
        socket: &mut S,
        connection: &Connection<A, D>,
        callbacks: &Callbacks,
        protocol: &mut impl Protocol<S, Action = A>,
    ) -> Result<()> {
        let session = &connection.session;
        let (tx, mut rx) = mpsc::channel(128);
        let closing = self.closing.clone();
        let dispatch = IN_CALLBACK.scope((), async move {
            while let Some(event) = rx.recv().await {
                if *closing.borrow() {
                    break;
                }
                callbacks
                    .fire_while(session, event, || !*closing.borrow())
                    .await;
            }
        });
        tokio::pin!(dispatch);
        let mut pending = VecDeque::new();
        let result = tokio::select! {
            biased;
            _ = self.closing.changed() => Ok(()),
            () = &mut dispatch => return Ok(()),
            result = converse(socket, session, &mut self.commands, &tx, protocol, &mut pending) => result,
        };
        connection.detach();
        self.commands.close();
        while self.commands.try_recv().is_ok() {}
        self.stopped.send_replace(true);
        // The final events may themselves be blocked by a full callback queue.
        // Give delivery and dispatch one shared deadline after the wire stops.
        if result.is_err() {
            pending.extend(protocol.failed());
        } else {
            pending.clear();
        }
        let drain = async {
            tokio::join!(dispatch, flush(tx, pending));
        };
        // External shutdown cancels a blocked application callback. A callback closing
        // its own session can return as soon as the wire stops, before dispatch drains.
        tokio::select! {
            biased;
            _ = self.abort.wait_for(|v| *v) => {},
            _ = tokio::time::timeout(Duration::from_secs(5), drain) => {},
        }
        if *self.closing.borrow() {
            Ok(())
        } else {
            result
        }
    }
}

// Own the last sender so dispatch finishes as soon as it has drained the FIFO.
async fn flush(tx: mpsc::Sender<Event>, pending: VecDeque<Event>) {
    for event in pending {
        if tx.send(event).await.is_err() {
            break;
        }
    }
}

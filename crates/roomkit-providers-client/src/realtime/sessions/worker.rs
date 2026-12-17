//! Open the session, dispatch its callbacks and coordinate shutdown.
use super::{Connection, Connections, Lifetime, Worker, exchange::converse};
use crate::realtime::{Callbacks, Event, IN_CALLBACK, Protocol, Result, Socket, lock};
use futures_util::FutureExt;
use roomkit::voice::{VoiceSession, VoiceSessionState};
use std::{
    collections::VecDeque,
    sync::{Arc, Weak},
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};

impl<A: Send> Worker<A> {
    pub(super) async fn run<D, P: Protocol<Action = A>>(
        mut self,
        c: Arc<Connection<A, D>>,
        open: impl Future<Output = Result<(Socket, Option<String>)>>,
        mut protocol: P,
        callbacks: Arc<Callbacks>,
        map: Weak<Connections<A, D>>,
        ready: oneshot::Sender<Result<()>>,
    ) {
        let _lifetime = Lifetime {
            connection: Arc::clone(&c),
            map,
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
        *lock(&c.session.provider_session_id) = Some(id.unwrap_or_else(|| c.session.id.clone()));
        if let Err(error) = c.session.set_state(VoiceSessionState::Active) {
            let _sent = ready.send(Err(error.into()));
        } else if ready.send(Ok(())).is_ok() {
            let exchange = self.exchange(&mut socket, &c.session, &callbacks, &mut protocol);
            let failure = match std::panic::AssertUnwindSafe(exchange).catch_unwind().await {
                Ok(Ok(())) => None,
                Ok(Err(error)) => Some(("connection_closed", error.to_string())),
                Err(_) => Some((
                    "callback_failed",
                    "a realtime session callback panicked".into(),
                )),
            };
            if let Some((code, message)) = failure {
                // RoomKit tears down playback and outstanding tool calls when it
                // receives an error for an ended session.
                c.end_once();
                callbacks.error(&c.session, code, &message);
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
        let _closed = tokio::time::timeout(Duration::from_secs(1), socket.close(None)).await;
    }

    async fn exchange(
        &mut self,
        socket: &mut Socket,
        session: &Arc<VoiceSession>,
        callbacks: &Callbacks,
        protocol: &mut impl Protocol<Action = A>,
    ) -> Result<()> {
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

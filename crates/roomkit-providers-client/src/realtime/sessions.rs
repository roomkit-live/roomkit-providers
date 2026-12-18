//! Registry and lifetime of a realtime session, including cancelled starts.
mod exchange;
#[cfg(test)]
mod tests;
mod worker;

use super::{Callbacks, IN_CALLBACK, Protocol, Result, Socket, lock};
use roomkit::voice::{VoiceSession, VoiceSessionState};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
};
use tokio::sync::{mpsc, oneshot, watch};

type Connections<A, D> = Mutex<HashMap<String, Arc<Connection<A, D>>>>;

#[derive(Debug)]
pub struct Sessions<A, D>(Arc<Connections<A, D>>);
impl<A, D> Default for Sessions<A, D> {
    fn default() -> Self {
        Self(Arc::default())
    }
}
impl<A, D> Drop for Sessions<A, D> {
    fn drop(&mut self) {
        for c in lock(&self.0).values() {
            c.request_close();
        }
    }
}

struct Opening<A, D>(Option<Arc<Connection<A, D>>>);
impl<A, D> Drop for Opening<A, D> {
    fn drop(&mut self) {
        if let Some(c) = &self.0 {
            c.request_close();
        }
    }
}
impl<A: Send + 'static, D: Send + Sync + 'static> Sessions<A, D> {
    /// Inspect a session by id for the synchronous provider status query.
    pub fn by_id(&self, id: &str) -> Option<Arc<Connection<A, D>>> {
        lock(&self.0).get(id).cloned()
    }
    pub fn get(&self, session: &VoiceSession) -> Option<Arc<Connection<A, D>>> {
        lock(&self.0)
            .get(&session.id)
            .filter(|c| std::ptr::eq(c.session.as_ref(), session))
            .cloned()
    }

    pub async fn start(
        &self,
        session: Arc<VoiceSession>,
        settings: D,
        callbacks: Arc<Callbacks>,
        open: impl Future<Output = Result<(Socket, Option<String>)>> + Send + 'static,
        protocol: impl Protocol<Action = A>,
    ) -> Result<()> {
        let (c, worker) = Connection::new(session, settings);
        {
            let mut map = lock(&self.0);
            if map
                .get(&c.session.id)
                .is_some_and(|old| old.session.state() != VoiceSessionState::Ended)
            {
                return Err("realtime session already connected".into());
            }
            map.insert(c.session.id.clone(), Arc::clone(&c));
        }
        let (started, ready) = oneshot::channel();
        tokio::spawn(worker.run(
            Arc::clone(&c),
            open,
            protocol,
            callbacks,
            Arc::downgrade(&self.0),
            started,
        ));
        let mut guard = Opening(Some(Arc::clone(&c)));
        if let Err(error) = ready.await? {
            c.stop().await;
            return Err(error);
        }
        guard.0 = None;
        Ok(())
    }

    pub async fn close(&self) {
        let connections: Vec<_> = lock(&self.0).values().cloned().collect();
        for c in connections {
            c.stop().await;
        }
    }
}

#[derive(Debug)]
pub struct Connection<A, D> {
    session: Arc<VoiceSession>,
    pub settings: D,
    ended: Mutex<bool>,
    commands: mpsc::Sender<Command<A>>,
    close: watch::Sender<bool>,
    abort: watch::Sender<bool>,
    stopped: watch::Receiver<bool>,
    done: watch::Receiver<bool>,
}
struct Command<A> {
    action: A,
    result: oneshot::Sender<Result<()>>,
}
struct Worker<A> {
    commands: mpsc::Receiver<Command<A>>,
    closing: watch::Receiver<bool>,
    abort: watch::Receiver<bool>,
    stopped: watch::Sender<bool>,
    done: watch::Sender<bool>,
}
impl<A, D> Connection<A, D> {
    fn new(session: Arc<VoiceSession>, settings: D) -> (Arc<Self>, Worker<A>) {
        let (commands, rx) = mpsc::channel(super::COMMAND_CAPACITY);
        let (close, closing) = watch::channel(false);
        let (abort, aborting) = watch::channel(false);
        let (stopped, wire_stopped) = watch::channel(false);
        let (finished, done) = watch::channel(false);
        (
            Arc::new(Self {
                ended: Mutex::new(false),
                session,
                settings,
                commands,
                close,
                abort,
                stopped: wire_stopped,
                done,
            }),
            Worker {
                commands: rx,
                closing,
                abort: aborting,
                stopped,
                done: finished,
            },
        )
    }
    pub async fn command(&self, action: A) -> Result<()> {
        let (result, rx) = oneshot::channel();
        self.commands
            .send(Command { action, result })
            .await
            .map_err(|_| "realtime connection closed")?;
        rx.await?
    }
    fn end_once(&self) {
        let mut ended = lock(&self.ended);
        if !*ended {
            let _ended = self.session.set_state(VoiceSessionState::Ended);
            *ended = true;
        }
    }
    fn request_close(&self) {
        self.abort.send_replace(true);
        self.close.send_replace(true);
    }
    pub async fn stop(&self) {
        let reentrant = IN_CALLBACK.try_with(|()| ()).is_ok();
        if !reentrant {
            self.abort.send_replace(true);
        }
        self.close.send_replace(true);
        let mut done = if reentrant {
            self.stopped.clone()
        } else {
            self.done.clone()
        };
        let _closed = done.wait_for(|x| *x).await;
        if reentrant {
            self.end_once();
        }
    }
}

// Callback futures belong to applications and may unwind or be cancelled.
struct Lifetime<A, D> {
    connection: Arc<Connection<A, D>>,
    map: Weak<Connections<A, D>>,
    stopped: watch::Sender<bool>,
    done: watch::Sender<bool>,
}
impl<A, D> Drop for Lifetime<A, D> {
    fn drop(&mut self) {
        let c = &self.connection;
        c.end_once();
        if let Some(map) = self.map.upgrade() {
            let mut current = lock(&map);
            if current
                .get(&c.session.id)
                .is_some_and(|x| Arc::ptr_eq(x, c))
            {
                current.remove(&c.session.id);
            }
        }
        self.stopped.send_replace(true);
        self.done.send_replace(true);
    }
}

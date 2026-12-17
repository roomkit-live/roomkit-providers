//! Session ownership, ordered writes and callback dispatch for realtime sockets.
use super::recovery::{Deferred, Recovery, Reopening};
use super::{Callbacks, Event, IN_CALLBACK, Result, Socket, lock};
use futures_util::{FutureExt, SinkExt, StreamExt};
use roomkit::voice::{VoiceSession, VoiceSessionState};
use serde_json::Value;
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::sync::{mpsc, oneshot, watch};
use tokio_tungstenite::tungstenite::Message;

pub trait Protocol: Send + 'static {
    type Action: Send;
    /// How to go on with the session over another socket, the vendor having
    /// closed this one with `code` or about to. `None` ends the session.
    fn reopen(&mut self, _code: Option<u16>) -> Option<Reopening> {
        None
    }
    /// Whether the vendor announced the end of this socket and nothing would be
    /// cut by leaving it now.
    fn leaving(&self) -> bool {
        false
    }
    /// What the lost socket will never finish: told before the session goes on
    /// over another one, or ends.
    fn cut(&mut self) -> Vec<Event> {
        Vec::new()
    }
    /// Whether an action sent between two sockets is microphone audio, which
    /// waits for the next one without holding its caller.
    fn is_audio(_action: &Self::Action) -> bool {
        false
    }
    /// A frame to send for each missing interval of microphone audio.
    /// The timer starts after setup and resets on every microphone write.
    fn silence(&self) -> Option<(Duration, Value)> {
        None
    }
    /// Drain remaining events when the connection cannot be recovered.
    fn failed(&mut self) -> Vec<Event> {
        self.cut()
    }
    /// End a billable session before closing its socket on local hangup.
    /// The worker bounds this handshake and delivery of any final usage.
    fn finish(
        &mut self,
        _socket: &mut Socket,
        _session: &VoiceSession,
    ) -> impl Future<Output = Vec<Event>> + Send {
        std::future::ready(Vec::new())
    }
    /// Optional events from an auxiliary stream. Polled alongside the main socket.
    fn background(&mut self) -> impl Future<Output = Vec<Event>> + Send {
        std::future::pending()
    }
    fn write(
        &mut self,
        socket: &mut Socket,
        action: Self::Action,
    ) -> impl Future<Output = Result<()>> + Send;
    fn receive(&mut self, session: &VoiceSession, message: Message) -> Result<Vec<Event>>;
}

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
        let (commands, rx) = mpsc::channel(64);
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
pub async fn send(socket: &mut Socket, event: &Value) -> Result<()> {
    tokio::time::timeout(
        Duration::from_secs(15),
        socket.send(Message::text(event.to_string())),
    )
    .await??;
    Ok(())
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
impl<A: Send> Worker<A> {
    async fn run<D, P: Protocol<Action = A>>(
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
            _=self.closing.changed()=>Err("connection closed during startup".into()),
            result=tokio::time::timeout(Duration::from_secs(20),open)=>result.map_err(roomkit::ChannelError::from).and_then(std::convert::identity),
        };
        match start {
            Ok((mut socket, id)) => {
                *lock(&c.session.provider_session_id) =
                    Some(id.unwrap_or_else(|| c.session.id.clone()));
                if let Err(error) = c.session.set_state(VoiceSessionState::Active) {
                    let _sent = ready.send(Err(error.into()));
                } else if ready.send(Ok(())).is_ok() {
                    let exchange =
                        self.exchange(&mut socket, &c.session, &callbacks, &mut protocol);
                    let failure = match std::panic::AssertUnwindSafe(exchange).catch_unwind().await
                    {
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
                let _closed =
                    tokio::time::timeout(Duration::from_secs(1), socket.close(None)).await;
            }
            Err(error) => {
                let _sent = ready.send(Err(error));
            }
        }
    }
    async fn exchange(
        &mut self,
        socket: &mut Socket,
        session: &Arc<VoiceSession>,
        callbacks: &Arc<Callbacks>,
        protocol: &mut impl Protocol<Action = A>,
    ) -> Result<()> {
        let (tx, mut rx) = mpsc::channel(128);
        let cb = Arc::clone(callbacks);
        let s = Arc::clone(session);
        let closing = self.closing.clone();
        let dispatch = IN_CALLBACK.scope((), async move {
            while let Some(event) = rx.recv().await {
                if *closing.borrow() {
                    break;
                }
                cb.fire_while(&s, event, || !*closing.borrow()).await;
            }
        });
        tokio::pin!(dispatch);
        let result = tokio::select! {
            biased;
            _=self.closing.changed()=>Ok(()),
            ()=&mut dispatch=>return Ok(()),
            result=drive(socket,session,&mut self.commands,&tx, protocol)=>result,
        };
        self.commands.close();
        while self.commands.try_recv().is_ok() {}
        drop(tx);
        self.stopped.send_replace(true);
        // External shutdown cancels a blocked application callback. A callback closing
        // its own session can return as soon as the wire stops, before dispatch drains.
        tokio::select! {
            biased;
            _=self.abort.wait_for(|v| *v)=>{},
            _=tokio::time::timeout(Duration::from_secs(5),dispatch)=>{},
        }
        if *self.closing.borrow() {
            Ok(())
        } else {
            result
        }
    }
}
async fn drive<P: Protocol>(
    socket: &mut Socket,
    session: &VoiceSession,
    commands: &mut mpsc::Receiver<Command<P::Action>>,
    callbacks: &mpsc::Sender<Event>,
    protocol: &mut P,
) -> Result<()> {
    // Apply backpressure before reading another frame. A callback can still
    // write a tool result or stop the session while its event queue is full.
    let mut pending = VecDeque::new();
    let result = converse(socket, session, commands, callbacks, protocol, &mut pending).await;
    if result.is_err() {
        // A callback waiting for a command must be free to drain the queue.
        commands.close();
        while commands.try_recv().is_ok() {}
        // The words already heard reach the application before the failure.
        pending.extend(protocol.failed());
        for event in pending {
            if callbacks.send(event).await.is_err() {
                break;
            }
        }
    }
    result
}

async fn converse<P: Protocol>(
    socket: &mut Socket,
    session: &VoiceSession,
    commands: &mut mpsc::Receiver<Command<P::Action>>,
    callbacks: &mpsc::Sender<Event>,
    protocol: &mut P,
    pending: &mut VecDeque<Event>,
) -> Result<()> {
    let mut recovery = Recovery::default();
    let mut silence = protocol.silence().map(|(period, frame)| {
        let mut timer = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        (timer, frame)
    });
    loop {
        let connected = !recovery.under_way();
        // Why the socket is lost, with the vendor's close code.
        let lost: Option<(Option<u16>, roomkit::ChannelError)> = tokio::select! {
            command = commands.recv() => {
                let Some(command) = command else { return Ok(()); };
                if connected {
                    if let Some((timer, _)) = &mut silence && P::is_audio(&command.action) {
                        timer.reset();
                    }
                    let result = protocol.write(socket, command.action).await;
                    let failed = result.is_err();
                    let _sent = command.result.send(result);
                    failed.then(|| (None, "realtime WebSocket write failed".into()))
                } else {
                    let audio = P::is_audio(&command.action);
                    recovery.defer(command.action, command.result, audio);
                    None
                }
            }
            frame = async {
                if let Some((timer, frame)) = &mut silence {
                    timer.tick().await;
                    frame
                } else {
                    std::future::pending().await
                }
            }, if connected && silence.is_some() => {
                send(socket, frame).await.err().map(|error| (None, error))
            }
            slot = callbacks.reserve(), if !pending.is_empty() => {
                if let Some(event) = pending.pop_front() {
                    slot?.send(event);
                }
                None
            }
            opened = recovery.opened(), if !connected => {
                match opened {
                    Ok(next) => {
                        *socket = next;
                        if let Some((timer, _)) = &mut silence {
                            timer.reset();
                        }
                        session.set_state(VoiceSessionState::Active)?;
                        resend(socket, protocol, &mut recovery.deferred)
                            .await
                            .err()
                            .map(|error| (None, error))
                    }
                    Err(error) => Some((None, error)),
                }
            }
            events = protocol.background(), if connected && pending.is_empty() => {
                pending.extend(events);
                None
            }
            message = socket.next(), if connected && pending.is_empty() => {
                let closed = || "upstream closed the realtime session".into();
                match message {
                    Some(Ok(Message::Close(frame))) => {
                        let _flushed = socket.flush().await;
                        Some((frame.map(|frame| frame.code.into()), closed()))
                    }
                    None => Some((None, closed())),
                    Some(Err(error)) => Some((None, error.into())),
                    Some(Ok(message)) => {
                        pending.extend(protocol.receive(session, message)?);
                        if !pending.is_empty() {
                            recovery.succeeded();
                        }
                        protocol.leaving().then(|| (None, closed()))
                    }
                }
            }
        };
        if let Some((code, cause)) = lost {
            pending.extend(protocol.cut());
            recovery.begin(protocol, code, cause)?;
            session.set_state(VoiceSessionState::Connecting)?;
            if connected {
                let _closed =
                    tokio::time::timeout(Duration::from_secs(1), socket.close(None)).await;
            }
        }
    }
}

/// Writes what waited for the socket, in the order it came.
async fn resend<P: Protocol>(
    socket: &mut Socket,
    protocol: &mut P,
    deferred: &mut VecDeque<Deferred<P::Action>>,
) -> Result<()> {
    while let Some(Deferred(action, caller)) = deferred.pop_front() {
        let result = protocol.write(socket, action).await;
        let failed = result.is_err();
        if let Some(caller) = caller {
            let _sent = caller.send(result);
        }
        if failed {
            return Err("realtime WebSocket write failed".into());
        }
    }
    Ok(())
}

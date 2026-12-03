use super::{Connections, OpenAiRealtimeConfig, Result, Settings, events::Turn, lock};
use crate::{
    live::callbacks::{Callbacks, Event},
    websocket::{Socket, dial},
};
use futures_util::{FutureExt, SinkExt, StreamExt};
use roomkit::voice::{VoiceSession, VoiceSessionState};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Weak},
    time::Duration,
};
use tokio::sync::{mpsc, oneshot, watch};
use tokio_tungstenite::tungstenite::Message;

pub(super) struct Connection {
    pub(super) session: Arc<VoiceSession>,
    pub(super) detail: Option<String>,
    ended: std::sync::Mutex<bool>,
    commands: mpsc::Sender<Command>,
    close: watch::Sender<bool>,
    abort: watch::Sender<bool>,
    stopped: watch::Receiver<bool>,
    done: watch::Receiver<bool>,
}
pub(super) enum Action {
    Send(Value, bool),
    Cancel,
}
struct Command {
    action: Action,
    result: oneshot::Sender<Result<()>>,
}
pub(super) struct Worker {
    commands: mpsc::Receiver<Command>,
    closing: watch::Receiver<bool>,
    abort: watch::Receiver<bool>,
    stopped: watch::Sender<bool>,
    done: watch::Sender<bool>,
}
impl Connection {
    pub(super) fn new(session: Arc<VoiceSession>, detail: Option<String>) -> (Arc<Self>, Worker) {
        let (commands, rx) = mpsc::channel(64);
        let (close, closing) = watch::channel(false);
        let (abort, aborting) = watch::channel(false);
        let (stopped, wire_stopped) = watch::channel(false);
        let (finished, done) = watch::channel(false);
        (
            Arc::new(Self {
                ended: std::sync::Mutex::new(false),
                session,
                detail,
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
    pub(super) async fn command(&self, action: Action) -> Result<()> {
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
    pub(super) fn request_close(&self) {
        self.abort.send_replace(true);
        self.close.send_replace(true);
    }
    pub(super) async fn stop(&self) {
        let reentrant = crate::live::callbacks::IN_CALLBACK
            .try_with(|()| ())
            .is_ok();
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
async fn send(socket: &mut Socket, event: &Value) -> Result<()> {
    tokio::time::timeout(
        Duration::from_secs(15),
        socket.send(Message::text(event.to_string())),
    )
    .await??;
    Ok(())
}
async fn open(config: &OpenAiRealtimeConfig, update: &Value) -> Result<(Socket, Option<String>)> {
    let mut socket = dial(config.url()?.as_str(), &config.api_key).await?;
    send(&mut socket, update).await?;
    let mut id = None;
    while let Some(message) = socket.next().await.transpose()? {
        match message {
            Message::Text(raw) => {
                let v: Value = serde_json::from_str(&raw)?;
                match v.get("type").and_then(Value::as_str) {
                    Some("session.created") => {
                        id = v
                            .pointer("/session/id")
                            .and_then(Value::as_str)
                            .map(str::to_owned);
                    }
                    Some("session.updated") => {
                        return Ok((
                            socket,
                            v.pointer("/session/id")
                                .and_then(Value::as_str)
                                .map(str::to_owned)
                                .or(id),
                        ));
                    }
                    Some("error") => {
                        return Err(v
                            .pointer("/error/message")
                            .and_then(Value::as_str)
                            .unwrap_or("session.update rejected")
                            .to_owned()
                            .into());
                    }
                    _ => {}
                }
            }
            Message::Close(_) => break,
            Message::Binary(_) | Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {}
        }
    }
    Err("connection closed before session.updated".into())
}
// Callback futures belong to applications and may unwind or be cancelled.
struct Lifetime {
    connection: Arc<Connection>,
    map: Weak<Connections>,
    stopped: watch::Sender<bool>,
    done: watch::Sender<bool>,
}
impl Drop for Lifetime {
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
impl Worker {
    pub(super) async fn run(
        mut self,
        c: Arc<Connection>,
        settings: Settings,
        config: Arc<OpenAiRealtimeConfig>,
        callbacks: Arc<Callbacks>,
        map: Weak<Connections>,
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
            result=tokio::time::timeout(Duration::from_secs(20),open(&config,&settings.update))=>result.map_err(roomkit::ChannelError::from).and_then(std::convert::identity),
        };
        match start {
            Ok((mut socket, id)) => {
                *lock(&c.session.provider_session_id) =
                    Some(id.unwrap_or_else(|| c.session.id.clone()));
                if let Err(error) = c.session.set_state(VoiceSessionState::Active) {
                    let _sent = ready.send(Err(error.into()));
                } else if ready.send(Ok(())).is_ok() {
                    self.notify_while_connected(&mut socket, &c.session, &callbacks)
                        .await;
                }
                let _closed =
                    tokio::time::timeout(Duration::from_secs(1), socket.close(None)).await;
            }
            Err(error) => {
                let _sent = ready.send(Err(error));
            }
        }
    }
    async fn notify_while_connected(
        &mut self,
        socket: &mut Socket,
        session: &Arc<VoiceSession>,
        callbacks: &Arc<Callbacks>,
    ) {
        if std::panic::AssertUnwindSafe(self.exchange(socket, session, callbacks))
            .catch_unwind()
            .await
            .is_err()
        {
            callbacks.error(
                session,
                "callback_failed",
                "a realtime session callback panicked",
            );
        }
    }
    async fn exchange(
        &mut self,
        socket: &mut Socket,
        session: &Arc<VoiceSession>,
        callbacks: &Arc<Callbacks>,
    ) {
        let (tx, mut rx) = mpsc::channel(128);
        let cb = Arc::clone(callbacks);
        let s = Arc::clone(session);
        let closing = self.closing.clone();
        let dispatch = crate::live::callbacks::IN_CALLBACK.scope((), async move {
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
            ()=&mut dispatch=>return,
            result=drive(socket,&mut self.commands,&tx)=>result,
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
        if let Err(error) = result
            && !*self.closing.borrow()
        {
            callbacks.error(session, "connection_closed", &error.to_string());
        }
    }
}
async fn drive(
    socket: &mut Socket,
    commands: &mut mpsc::Receiver<Command>,
    callbacks: &mpsc::Sender<Event>,
) -> Result<()> {
    let mut turn = Turn::default();
    loop {
        tokio::select! {
            command=commands.recv()=>{
                let Some(command)=command else { return Ok(()); };
                let result=write(socket,command.action,&mut turn).await;
                let failed=result.is_err();
                let _sent=command.result.send(result);
                if failed { return Err("OpenAI Realtime write failed".into()); }
            }
            message=socket.next()=>{
                match message.transpose()? {
                    Some(Message::Text(raw))=>{
                        let value=serde_json::from_str(&raw)?;
                        if let Some(error)=super::events::response_error(&value) {
                            callbacks.try_send(error).map_err(|_|"OpenAI Realtime callbacks fell behind")?;
                        }
                        if let Some(event)=turn.event(&value)? {
                            callbacks.try_send(event).map_err(|_|"OpenAI Realtime callbacks fell behind")?;
                        }
                    }
                    None | Some(Message::Close(_))=>return Err("upstream closed the realtime session".into()),
                    _=>{}
                }
            }
        }
    }
}
async fn write(socket: &mut Socket, action: Action, turn: &mut Turn) -> Result<()> {
    match action {
        Action::Send(event, respond) => {
            send(socket, &event).await?;
            if respond && !turn.active && !turn.requested {
                send(socket, &json!({"type":"response.create"})).await?;
                turn.requested = true;
            }
        }
        Action::Cancel if turn.active || turn.requested => {
            send(socket, &json!({"type":"response.cancel"})).await?;
        }
        Action::Cancel => {}
    }
    Ok(())
}

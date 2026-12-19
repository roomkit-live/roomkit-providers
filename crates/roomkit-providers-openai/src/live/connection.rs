use super::socket::{Socket, handshake, normal_close};
use super::{
    Connections, Result,
    audio::Format,
    callbacks::{Callbacks, Event, IN_CALLBACK},
    calls::Calls,
    config::OpenAiLiveConfig,
    events::Events,
    lock,
};
use futures_util::{
    SinkExt, StreamExt,
    stream::{SplitSink, SplitStream},
};
use roomkit::voice::{VoiceSession, VoiceSessionState};
use roomkit_realtime::ConnectOptions;
use serde_json::{Value, json};
use std::{
    future::pending,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{Mutex as AsyncMutex, mpsc, oneshot, watch},
    time::{Instant, sleep_until, timeout},
};
use tokio_tungstenite::tungstenite::Message;
const IO_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) struct Connection {
    pub(super) session: Arc<VoiceSession>,
    map: Weak<Connections>,
    pub(super) format: Format,
    pub(super) backend_model: String,
    pub(super) options: AsyncMutex<ConnectOptions>,
    pub(super) calls: Mutex<Calls>,
    pub(super) responding: AtomicBool,
    pub(super) close: watch::Sender<bool>,
    pub(super) ready: AtomicBool,
    writer: AsyncMutex<Option<SplitSink<Socket, Message>>>,
    ended: Mutex<bool>,
    orderly: AtomicBool,
    write_failure: Mutex<Option<String>>,
    finished: watch::Sender<bool>,
    delivered: watch::Sender<bool>,
}
impl Connection {
    pub(super) fn new(
        session: Arc<VoiceSession>,
        map: Weak<Connections>,
        format: Format,
        options: ConnectOptions,
        model: String,
    ) -> Self {
        Self {
            session,
            map,
            format,
            backend_model: model,
            options: AsyncMutex::new(options),
            calls: Mutex::default(),
            responding: false.into(),
            close: watch::channel(false).0,
            ready: false.into(),
            writer: AsyncMutex::new(None),
            ended: Mutex::new(false),
            orderly: AtomicBool::new(false),
            write_failure: Mutex::default(),
            finished: watch::channel(false).0,
            delivered: watch::channel(false).0,
        }
    }
    pub(super) fn active(&self) -> bool {
        self.ready.load(Ordering::Acquire) && !*self.close.borrow()
    }
    pub(super) async fn send(&self, value: Value) -> Result<()> {
        timeout(IO_TIMEOUT, async {
            let mut writer = self.writer.lock().await;
            let sink = writer.as_mut().ok_or("GPT-Live socket closed")?;
            sink.send(Message::text(value.to_string())).await?;
            Ok(())
        })
        .await?
    }
    pub(super) async fn resume(&self) -> Result<()> {
        self.send(json!({"type":"response.create"})).await
    }
    pub(super) async fn result(self: &Arc<Self>, id: &str, output: Value) -> Result<()> {
        let Some(key) = lock(&self.calls).begin_output(id) else {
            return Ok(());
        };
        // A cancelled caller must not leave a half-submitted output permanently
        // holding this response. Complete the socket operation independently.
        let connection = Arc::clone(self);
        let output = json!({
            "type":"response.item.create",
            "item":{"type":"function_call_output","call_id":id,"output":output}
        });
        tokio::spawn(async move {
            let result = connection.finish_output(&key, output).await;
            if result.is_err() {
                *lock(&connection.write_failure) = Some("GPT-Live tool output failed".into());
                connection.request_close();
            }
            result
        })
        .await?
    }
    async fn finish_output(&self, key: &str, output: Value) -> Result<()> {
        self.send(output).await?;
        let resume = lock(&self.calls).sent(key);
        if resume {
            self.resume().await?;
        }
        Ok(())
    }
    pub(super) fn request_close(&self) {
        self.close.send_replace(true);
    }
    pub(super) async fn stop(&self) {
        self.request_close();
        // Two callbacks can each close the entire provider. Neither may join
        // another callback worker that is waiting for its own close to finish.
        let reentrant = IN_CALLBACK.try_with(|()| ()).is_ok();
        let signal = if reentrant {
            &self.finished
        } else {
            &self.delivered
        };
        let mut done = signal.subscribe();
        drop(done.wait_for(|v| *v).await);
        if reentrant && self.orderly.load(Ordering::Acquire) {
            self.end_once();
        }
    }
    // A handshake can finish on another worker after the caller has
    // dropped its connect future. Publish only for the current connection.
    fn activate(&self, id: Option<String>) -> Result<()> {
        let map = self
            .map
            .upgrade()
            .ok_or("provider dropped during startup")?;
        let current = lock(&map);
        if *self.close.borrow()
            || !current
                .get(&self.session.id)
                .is_some_and(|c| std::ptr::eq(c.as_ref(), self))
        {
            return Err("connection closed during startup".into());
        }
        *lock(&self.session.provider_session_id) =
            Some(id.unwrap_or_else(|| self.session.id.clone()));
        self.session.set_state(VoiceSessionState::Active)?;
        Ok(())
    }
    // The wire stops before callbacks drain. A replacement may occupy the
    // id in that interval, including a new connection of the same session.
    pub(super) fn detach(&self) {
        if let Some(map) = self.map.upgrade() {
            let mut current = lock(&map);
            if current
                .get(&self.session.id)
                .is_some_and(|c| std::ptr::eq(c.as_ref(), self))
            {
                current.remove(&self.session.id);
            }
        }
    }
    pub(super) fn end_once(&self) -> bool {
        let mut ended = lock(&self.ended);
        if std::mem::replace(&mut *ended, true) {
            return false;
        }
        let map = self.map.upgrade();
        let current = map.as_ref().map(|m| lock(m));
        if current
            .as_ref()
            .and_then(|m| m.get(&self.session.id))
            .is_some_and(|c| {
                !std::ptr::eq(c.as_ref(), self) && Arc::ptr_eq(&c.session, &self.session)
            })
        {
            return false;
        }
        // The replacement may already have disconnected during the drain.
        if self.session.state() == VoiceSessionState::Ended {
            return false;
        }
        let _ended = self.session.set_state(VoiceSessionState::Ended);
        true
    }
    pub(super) async fn serve(
        self: &Arc<Self>,
        config: &OpenAiLiveConfig<super::LiveReasoning>,
        start: Value,
        callbacks: Arc<Callbacks>,
        started: oneshot::Sender<Result<()>>,
    ) {
        let (tx, rx) = mpsc::channel(256);
        let connection = Arc::clone(self);
        let worker = tokio::spawn(async move {
            super::callbacks::run(&callbacks, connection, rx).await;
        });
        let mut events = Events::new(tx, config.turn_gap);
        let mut closing = self.close.subscribe();
        let opening = tokio::select! {
            result = timeout(IO_TIMEOUT, self.open(config, start)) => result.map_err(Into::into).and_then(|r|r),
            () = wait_close(&mut closing) => Err("GPT-Live connection cancelled".into()),
        };
        let terminal = match opening {
            Ok(stream) => {
                self.ready.store(true, Ordering::Release);
                let _sent = started.send(Ok(()));
                let outcome = self
                    .receive(stream, &mut events, config.close_timeout)
                    .await;
                lock(&self.write_failure).take().or_else(|| {
                    if *self.close.borrow() {
                        None
                    } else {
                        Some(outcome.err().map_or_else(
                            || "GPT-Live session closed".to_owned(),
                            |error| error.to_string(),
                        ))
                    }
                })
            }
            Err(error) => {
                let _sent = started.send(Err(error));
                None
            }
        };
        // Keep an orderly close joinable by concurrent callers until the
        // worker finishes. A new connect can already replace a closing entry.
        if terminal.is_some() {
            self.detach();
        }
        events.ending();
        self.ready.store(false, Ordering::Release);
        drop(self.writer.lock().await.take());
        if terminal.is_none() {
            let _turns = events.finish_turns(self, true);
        } else {
            self.responding.store(false, Ordering::Release);
        }
        let ids = lock(&self.calls).abandon();
        if !ids.is_empty() {
            let _sent = events.push(Event::Cancelled(ids));
        }
        self.orderly.store(terminal.is_none(), Ordering::Release);
        let _queued = events.push(Event::Ended(terminal));
        drop(events);
        self.finished.send_replace(true);
        let _joined = worker.await;
        self.end_once();
        self.detach();
        self.delivered.send_replace(true);
    }
    async fn open(
        &self,
        config: &OpenAiLiveConfig<super::LiveReasoning>,
        start: Value,
    ) -> Result<SplitStream<Socket>> {
        let (socket, id) = handshake(config, start).await?;
        self.activate(id)?;
        let (writer, stream) = socket.split();
        *self.writer.lock().await = Some(writer);
        Ok(stream)
    }
    async fn receive(
        &self,
        mut stream: SplitStream<Socket>,
        events: &mut Events,
        close_timeout: Duration,
    ) -> Result<()> {
        let mut closing = self.close.subscribe();
        let mut close_deadline = None;
        loop {
            tokio::select! {
                () = wait_close(&mut closing), if close_deadline.is_none() => {
                    self.send(json!({"type":"session.close"})).await?;
                    close_deadline = Some(Instant::now() + close_timeout);
                }
                () = deadline(close_deadline) => {
                    self.close_socket().await;
                    let _peer = timeout(Duration::from_secs(2), wait_peer(&mut stream)).await;
                    return Ok(());
                }
                () = deadline(events.deadline()) => events.finish_turns(self, false)?,
                message = async {
                    if close_deadline.is_none() { events.writable().await?; }
                    Ok::<_, roomkit::ChannelError>(stream.next().await)
                } => {
                    if self.received(message?.transpose()?, events).await? { return Ok(()); }
                }
            }
        }
    }
    async fn received(&self, message: Option<Message>, events: &mut Events) -> Result<bool> {
        match message {
            Some(Message::Text(raw)) => {
                if let Ok(event) = serde_json::from_str::<Value>(&raw)
                    && events.handle(self, &event).await?
                {
                    self.close_socket().await;
                    return Ok(true);
                }
            }
            Some(Message::Close(_)) | None => {
                if let Some(writer) = self.writer.lock().await.as_mut() {
                    writer.flush().await?;
                }
                if *self.close.borrow() {
                    return Ok(true);
                }
                return Err("GPT-Live peer closed".into());
            }
            Some(_) => {}
        }
        Ok(false)
    }
    async fn close_socket(&self) {
        if let Some(writer) = self.writer.lock().await.as_mut() {
            let _sent = timeout(
                Duration::from_secs(2),
                writer.send(Message::Close(Some(normal_close()))),
            )
            .await;
        }
    }
}
async fn wait_peer(stream: &mut SplitStream<Socket>) {
    while let Some(Ok(message)) = stream.next().await {
        if message.is_close() {
            break;
        }
    }
}
async fn wait_close(closing: &mut watch::Receiver<bool>) {
    drop(closing.wait_for(|requested| *requested).await);
}
async fn deadline(at: Option<Instant>) {
    if let Some(at) = at {
        sleep_until(at).await;
    } else {
        pending::<()>().await;
    }
}

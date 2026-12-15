//! An explicitly opened device link, line or text session. No Python callbacks run
//! on the SDK runtime. The owner can cancel at any stage, including setup.
mod contacts;
mod hangup;
mod text;

use std::{
    fs::File,
    path::PathBuf,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

use pyo3::{
    exceptions::{PyRuntimeError, PyValueError},
    prelude::*,
    types::PyBytes,
};
use tokio::{
    sync::{oneshot, watch},
    time::{sleep, timeout},
};
use tokio_util::sync::CancellationToken;
use whatsapp_rust::{
    CallError, PresencePolicy, async_channel,
    prelude::{
        Bot, BotRunOutcome, Client, ConflictKind, Jid, ProtocolTerminalReason, RunCompletionReason,
        SqliteStore,
    },
    wacore::iq::usync::IsOnWhatsAppResult,
    wacore::store::DevicePropsOverride,
    wacore::types::events::ConnectFailureReason,
};

const FRAME_BYTES: usize = 960 * 2;

enum Command {
    Dial(Jid),
    SendText(text::Request),
    LoadContacts,
}

enum Status {
    Connecting,
    Qr(String, Instant),
    Ready(String),
    Contacts(Vec<(String, String)>),
    Dialing,
    Answered,
    Ended(&'static str),
    Unlinked,
    Locked,
    Replaced,
    Failed(&'static str),
    Closed,
}

impl Status {
    fn name(&self) -> &'static str {
        match self {
            Self::Connecting => "connecting",
            Self::Qr(_, expiry) if *expiry > Instant::now() => "qr",
            Self::Qr(..) => "connecting",
            Self::Ready(_) => "ready",
            Self::Contacts(_) => "contacts",
            Self::Dialing => "dialing",
            Self::Answered => "answered",
            Self::Ended(_) => "ended",
            Self::Unlinked => "unlinked",
            Self::Locked => "locked",
            Self::Replaced => "replaced",
            Self::Failed(_) => "failed",
            Self::Closed => "closed",
        }
    }
}

#[pyclass(frozen)]
struct Session {
    status: watch::Receiver<Status>,
    command: Mutex<Option<oneshot::Sender<Command>>>,
    mic: async_channel::Sender<Vec<i16>>,
    speaker: async_channel::Receiver<Vec<i16>>,
    stop: CancellationToken,
    worker: Option<thread::JoinHandle<()>>,
    text: Option<text::Endpoint>,
}

struct Worker {
    status: watch::Sender<Status>,
    command: oneshot::Receiver<Command>,
    device_name: String,
    text: Option<text::Service>,
    mic: async_channel::Receiver<Vec<i16>>,
    speaker: async_channel::Sender<Vec<i16>>,
    stop: CancellationToken,
}

// LoggedOut events include locked accounts and unknown conflicts. Use the
// driver's terminal reason, which also survives a race with callback delivery.
fn terminal_status(reason: ProtocolTerminalReason) -> Status {
    use ProtocolTerminalReason::{Conflict, ConnectFailure, StreamErrorCode};
    match reason {
        Conflict(ConflictKind::DeviceRemoved)
        | StreamErrorCode(401 | 516)
        | ConnectFailure(ConnectFailureReason::LoggedOut) => Status::Unlinked,
        Conflict(ConflictKind::Replaced) | StreamErrorCode(409) => Status::Replaced,
        ConnectFailure(ConnectFailureReason::AccountLocked | ConnectFailureReason::TempBanned) => {
            Status::Locked
        }
        _ => Status::Failed("connection_refused"),
    }
}

async fn release_client(client: Arc<Client>) -> Result<(), ()> {
    let released = client.store_release();
    let shutdown = timeout(Duration::from_secs(8), client.shutdown())
        .await
        .map_err(|_| ())?;
    drop(client);
    if !shutdown.is_clean() {
        return Err(());
    }
    timeout(Duration::from_secs(8), released.wait())
        .await
        .map_err(|_| ())?;
    Ok(())
}

impl Worker {
    async fn build(&self, store: SqliteStore, pairing: bool) -> Result<Bot, ()> {
        let qr = self.status.clone();
        Bot::builder()
            .with_backend(store)
            .with_device_props(DevicePropsOverride::new().with_os(self.device_name.clone()))
            .skip_history_sync()
            .with_presence_policy(PresencePolicy::Manual)
            .on_qr_code(move |code, ttl| {
                qr.send_if_modified(|state| {
                    if !matches!(state, Status::Connecting | Status::Qr(..)) {
                        return false;
                    }
                    *state = if pairing {
                        Status::Qr(code, Instant::now() + ttl)
                    } else {
                        Status::Unlinked
                    };
                    true
                });
                async {}
            })
            .build()
            .await
            .map_err(|_| ())
    }

    async fn run(mut self, path: &str, account: Option<String>) -> Result<(), ()> {
        let mut store = SqliteStore::open(path).await.map_err(|_| ())?;
        let mut retried = false;
        loop {
            let database = store.database();
            let id = store.device_id();
            let bot = self.build(store, account.is_none()).await?;
            let client = bot.client();
            // Never provision or replace a device outside explicit pairing.
            if let Some(expected) = account.as_deref()
                && client.pn().is_none_or(|pn| pn.user.as_str() != expected)
            {
                self.status.send_replace(Status::Unlinked);
                return Err(());
            }
            if self.stop.is_cancelled() {
                return Ok(());
            }
            let can_relink = account.is_none() && client.pn().is_some() && !retried;
            let _subscription = self.text.as_ref().map(|service| {
                service.register(&client);
                client.subscribe_handler(service.inbox.clone())
            });
            let mut driver = bot.spawn();
            let stop = self.stop.child_token();
            let outcome = {
                let service = self.serve(client.clone(), account.as_deref(), &stop);
                tokio::pin!(service);
                tokio::select! {
                    result = &mut service => {
                        // Flush credentials before reporting a successful link.
                        let shutdown = timeout(Duration::from_secs(8), driver.shutdown())
                            .await.map_err(|_| ())?;
                        return if shutdown.is_clean() { result } else { Err(()) };
                    }
                    outcome = &mut driver => {
                        stop.cancel();
                        let _ = service.await;
                        outcome
                    }
                }
            };
            drop(driver);
            let BotRunOutcome::Completed(RunCompletionReason::AutoReconnectDisabled {
                protocol_error: Some(reason),
                ..
            }) = outcome
            else {
                return Err(());
            };
            let status = terminal_status(reason);
            if !can_relink || !matches!(status, Status::Unlinked) {
                self.status.send_replace(status);
                return Err(());
            }

            // Revoking a linked device on the phone stops the driver but leaves
            // its keys in SQLite. Fence the old writers, then let the SDK reset
            // just this device atomically. Keep the same file lock through retry.
            self.status.send_replace(Status::Connecting);
            release_client(client).await?;
            if self.stop.is_cancelled() {
                return Ok(());
            }
            store = database.reset_device(id).await.map_err(|_| ())?;
            retried = true;
        }
    }

    async fn serve(
        &mut self,
        client: Arc<Client>,
        account: Option<&str>,
        stop: &CancellationToken,
    ) -> Result<(), ()> {
        tokio::select! {
            biased;
            _ = stop.cancelled() => return Ok(()),
            result = client.wait_for_session_ready(Duration::from_secs(180)) => result.map_err(|_| ())?,
        };
        let phone = client.pn().ok_or(())?.user.to_string();
        if account.is_some_and(|expected| expected != phone) {
            self.status.send_replace(Status::Unlinked);
            return Err(());
        }
        let Some(account) = account else {
            self.status.send_replace(Status::Ready(phone));
            stop.cancelled().await;
            return Ok(());
        };
        if let Some(service) = &self.text {
            self.status.send_replace(Status::Ready(phone));
            service.run(&client, account, stop).await;
            return Ok(());
        }
        self.use_line(client, account, stop).await
    }

    async fn use_line(
        &mut self,
        client: Arc<Client>,
        account: &str,
        stop: &CancellationToken,
    ) -> Result<(), ()> {
        self.status.send_replace(Status::Ready(account.to_owned()));
        let command = tokio::select! {
            biased;
            _ = stop.cancelled() => return Ok(()),
            target = &mut self.command => target.map_err(|_| ())?,
        };
        if !client.is_session_ready() || client.pn().is_none_or(|pn| pn.user.as_str() != account) {
            return Err(());
        }
        match command {
            Command::SendText(request) => {
                request.dispatch(&client, account, stop).await;
                Ok(())
            }
            Command::LoadContacts => {
                let rows = contacts::snapshot(&client).await?;
                self.status.send_replace(Status::Contacts(rows));
                Ok(())
            }
            Command::Dial(peer) => {
                call(
                    client,
                    peer,
                    self.mic.clone(),
                    self.speaker.clone(),
                    &self.status,
                    stop,
                )
                .await
            }
        }
    }
}

// A newly paired device may only know its own LID. The VoIP device
// query alone need not return a mapping. Resolve only the approved PN.
async fn resolve_peer(client: &Client, peer: &Jid) -> Result<Jid, &'static str> {
    if let Some(entry) = client
        .get_lid_pn_entry(peer)
        .await
        .map_err(|_| "identity_store")?
    {
        return Ok(Jid::lid(entry.lid.as_ref()));
    }
    let rows = client
        .contacts()
        .is_on_whatsapp(std::slice::from_ref(peer))
        .await
        .map_err(|_| "lookup_failed")?;
    approved_peer(peer, &rows)
}

fn approved_peer(peer: &Jid, rows: &[IsOnWhatsAppResult]) -> Result<Jid, &'static str> {
    let [row] = rows else {
        return Err("recipient_unresolved");
    };
    if row.jid != *peer
        || row.pn_jid.as_ref().is_some_and(|pn| pn != peer)
        || row.contact_error.is_some()
        || row.lid_error.is_some()
    {
        return Err("recipient_unresolved");
    }
    if !row.is_registered {
        return Err("recipient_unavailable");
    }
    // A registered PN without an explicit LID still has the SDK's
    // device-discovery path. Never interpret phone digits as a LID.
    Ok(row
        .lid
        .clone()
        .filter(Jid::is_lid)
        .unwrap_or_else(|| peer.clone()))
}

// Never format an SDK error. Some variants carry addresses or server text.
fn call_failure(error: CallError) -> &'static str {
    match error {
        CallError::NoDevices => "no_devices",
        CallError::MissingDeviceIdentity => "missing_device_identity",
        CallError::Media("no own LID") => "missing_own_identity",
        CallError::Media("no known LID for the PN callee; cannot derive media keys") => {
            "recipient_unresolved"
        }
        CallError::Media(_) => "media_setup",
        CallError::Send(_) => "offer_send",
        CallError::Response(_) => "offer_response",
        CallError::ResponseTimeout => "offer_timeout",
        CallError::Connect(_) => "relay_connect",
        CallError::CallEndedDuringSetup => "ended_during_setup",
        CallError::Setup(_) => "call_setup",
        _ => "offer_failed",
    }
}

async fn call(
    client: Arc<Client>,
    peer: Jid,
    mic: async_channel::Receiver<Vec<i16>>,
    speaker: async_channel::Sender<Vec<i16>>,
    status: &watch::Sender<Status>,
    stop: &CancellationToken,
) -> Result<(), ()> {
    let voip = client.voip();
    let outgoing = async {
        let resolved = resolve_peer(&client, &peer).await?;
        voip.call(&resolved)
            .audio_opus(mic, speaker)
            .start()
            .await
            .map_err(call_failure)
    };
    let handle = tokio::select! {
        biased;
        _ = stop.cancelled() => return Ok(()),
        result = outgoing => result.map_err(|code| {
            status.send_replace(Status::Failed(code));
        })?,
    };
    status.send_replace(Status::Dialing);
    // Sending an offer is not pickup. A single device rejecting an offer
    // doesn't imply that all the recipient's devices rejected the call.
    let mut answered = false;
    let termination = loop {
        tokio::select! {
            _ = stop.cancelled() => {
                break hangup::terminate(&client, &handle, answered || handle.media_connected()).await;
            }
            _ = handle.wait_ended() => break "already_ended",
            _ = sleep(Duration::from_millis(20)), if !answered => {
                if handle.media_connected() {
                    answered = true;
                    status.send_replace(Status::Answered);
                }
            }
        }
    };
    status.send_replace(Status::Ended(termination));
    Ok(())
}

fn destination(number: &str) -> Option<Jid> {
    let digits = number.strip_prefix('+')?;
    ((2..=15).contains(&digits.len())
        && !digits.starts_with('0')
        && digits.bytes().all(|b| b.is_ascii_digit()))
    .then(|| Jid::pn(digits))
}

#[pymethods]
impl Session {
    #[new]
    #[pyo3(signature = (directory, account=None, *, device_name="RoomKit", text_groups=None))]
    fn new(
        directory: PathBuf,
        account: Option<String>,
        device_name: &str,
        text_groups: Option<bool>,
    ) -> PyResult<Self> {
        if text_groups.is_some() && account.is_none() {
            return Err(PyValueError::new_err("Link WhatsApp before enabling text"));
        }
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("session.lock"))?;
        lock.try_lock()
            .map_err(|_| PyRuntimeError::new_err("WhatsApp session in use"))?;
        let path = directory
            .join("device.db")
            .into_os_string()
            .into_string()
            .map_err(|_| PyValueError::new_err("Invalid device path"))?;
        let (mut session, mut worker) = Self::channels(
            account.is_some() && text_groups.is_none(),
            CancellationToken::new(),
        );
        worker.device_name = device_name.into();
        if let Some(groups) = text_groups {
            let (endpoint, service) = text::open(groups);
            session.text = Some(endpoint);
            worker.text = Some(service);
        }
        let tx = worker.status.clone();
        let worker = thread::Builder::new()
            .name("whatsapp".into())
            .stack_size(8 << 20)
            .spawn(move || {
                let _lock = lock;
                let result = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .thread_stack_size(8 << 20)
                    .enable_all()
                    .build()
                    .map_err(|_| ())
                    .and_then(|runtime| {
                        let result = runtime.block_on(worker.run(&path, account));
                        runtime.shutdown_timeout(Duration::from_secs(2));
                        result
                    });
                finish(&tx, result);
            })?;
        session.worker = Some(worker);
        Ok(session)
    }

    fn open_line(&self) -> PyResult<Self> {
        let text = self.messaging()?;
        let (session, worker) = Self::channels(true, self.stop.child_token());
        text.lend(worker)?;
        Ok(session)
    }

    fn read_text(&self) -> PyResult<Option<text::IncomingText>> {
        if self.state() == "reconnecting" {
            return Ok(None);
        }
        self.messaging()?.read()
    }

    fn send_text(&self, to: &str, body: String) -> PyResult<text::PendingText> {
        self.messaging()?.submit(to, body)
    }

    #[getter]
    fn state(&self) -> &'static str {
        let status = self.status.borrow();
        let state = status.name();
        let finished = self.finished();
        if let (Status::Ready(account), Some(text)) = (&*status, &self.text)
            && !finished
            && !text.ready(account)
        {
            return "reconnecting";
        }
        if finished
            && !matches!(
                state,
                "closed" | "ended" | "unlinked" | "contacts" | "locked" | "replaced"
            )
        {
            return "failed";
        }
        state
    }

    #[getter]
    fn hangup_status(&self) -> Option<&'static str> {
        match &*self.status.borrow() {
            Status::Ended(status) => Some(status),
            _ => None,
        }
    }

    #[getter]
    fn failure(&self) -> Option<&'static str> {
        match &*self.status.borrow() {
            Status::Failed(code) => Some(code),
            Status::Unlinked => Some("unlinked"),
            Status::Locked => Some("locked"),
            Status::Replaced => Some("replaced"),
            _ => None,
        }
    }

    #[getter]
    fn finished(&self) -> bool {
        match &self.worker {
            Some(thread) => thread.is_finished(),
            // A borrowed line's only sender belongs to its operation.
            None => self.status.has_changed().is_err(),
        }
    }

    #[getter]
    fn qr(&self) -> Option<String> {
        match &*self.status.borrow() {
            Status::Qr(code, expiry) if *expiry > Instant::now() => Some(code.clone()),
            _ => None,
        }
    }

    #[getter]
    fn account(&self) -> Option<String> {
        match &*self.status.borrow() {
            Status::Ready(phone) => Some(phone.clone()),
            _ => None,
        }
    }

    // An outbound-only operation on an ordinary restored session. No
    // subscription to Event::Messages and no long-lived text service.
    fn send_text_once(&self, number: &str, body: String) -> PyResult<text::PendingText> {
        let peer = destination(number).ok_or_else(|| PyValueError::new_err("Expected E.164"))?;
        let (request, pending) = text::Request::new(peer, body)?;
        self.send(Command::SendText(request))?;
        Ok(pending)
    }

    fn dial(&self, number: &str) -> PyResult<()> {
        let peer = destination(number).ok_or_else(|| PyValueError::new_err("Expected E.164"))?;
        self.send(Command::Dial(peer))
    }

    fn load_contacts(&self) -> PyResult<()> {
        self.send(Command::LoadContacts)
    }

    #[getter]
    fn contacts(&self) -> Option<Vec<(String, String)>> {
        match &*self.status.borrow() {
            Status::Contacts(rows) if self.finished() => Some(rows.clone()),
            _ => None,
        }
    }

    fn write(&self, pcm: &[u8]) -> PyResult<bool> {
        if pcm.len() != FRAME_BYTES {
            return Err(PyValueError::new_err(
                "Expected 60 ms of mono PCM16 at 16 kHz",
            ));
        }
        let samples = pcm
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(i16::from_le_bytes)
            .collect();
        Ok(self.mic.try_send(samples).is_ok())
    }

    fn read<'py>(&self, py: Python<'py>) -> Option<Bound<'py, PyBytes>> {
        let samples = self.speaker.try_recv().ok()?;
        let bytes: Vec<u8> = samples.into_iter().flat_map(i16::to_le_bytes).collect();
        Some(PyBytes::new(py, &bytes))
    }

    fn close(&self) {
        self.stop.cancel();
    }
}

fn finish(tx: &watch::Sender<Status>, result: Result<(), ()>) {
    tx.send_modify(|state| {
        if matches!(state, Status::Contacts(_)) && result.is_ok() {
            return;
        }
        if !matches!(
            state,
            Status::Ended(_)
                | Status::Unlinked
                | Status::Locked
                | Status::Replaced
                | Status::Failed(_)
        ) {
            *state = if result.is_ok() {
                Status::Closed
            } else {
                Status::Failed(match state {
                    Status::Connecting | Status::Qr(..) => "connection_failed",
                    Status::Ready(_) => "session_lost",
                    Status::Dialing | Status::Answered => "call_disconnected",
                    _ => "worker_failed",
                })
            };
        }
    });
}

impl Session {
    fn channels(allow_command: bool, stop: CancellationToken) -> (Self, Worker) {
        let (tx, status) = watch::channel(Status::Connecting);
        let (target, command) = oneshot::channel();
        let (mic, source) = async_channel::bounded(1);
        let (sink, speaker) = async_channel::bounded(8);
        let worker = Worker {
            status: tx,
            command,
            device_name: String::new(),
            text: None,
            mic: source,
            speaker: sink,
            stop: stop.clone(),
        };
        let session = Self {
            status,
            command: Mutex::new(allow_command.then_some(target)),
            mic,
            speaker,
            stop,
            worker: None,
            text: None,
        };
        (session, worker)
    }

    fn messaging(&self) -> PyResult<&text::Endpoint> {
        self.text
            .as_ref()
            .filter(|_| self.state() == "ready" && !self.stop.is_cancelled())
            .ok_or_else(|| PyRuntimeError::new_err("WhatsApp text is not ready"))
    }

    fn send(&self, command: Command) -> PyResult<()> {
        if self.state() != "ready" || self.stop.is_cancelled() {
            return Err(PyRuntimeError::new_err("WhatsApp not ready"));
        }
        self.command
            .lock()
            .unwrap()
            .take()
            .and_then(|tx| tx.send(command).ok())
            .ok_or_else(|| PyRuntimeError::new_err("WhatsApp session already used"))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.close();
    }
}

#[pymodule]
fn _native(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_class::<text::IncomingText>()?;
    module.add_class::<text::PendingText>()?;
    module.add_class::<Session>()
}

#[cfg(test)]
mod tests {
    use super::*;
    use whatsapp_rust::test_support::CallFixture;

    type Result = std::result::Result<(), Box<dyn std::error::Error + Send + Sync>>;

    #[test]
    fn distinguish_revocation_from_conflicts_and_temporary_errors() {
        use ProtocolTerminalReason::{Conflict, ConnectFailure, StreamErrorCode};
        for reason in [
            Conflict(ConflictKind::DeviceRemoved),
            StreamErrorCode(401),
            StreamErrorCode(516),
            ConnectFailure(ConnectFailureReason::LoggedOut),
        ] {
            assert_eq!(terminal_status(reason).name(), "unlinked");
        }
        assert_eq!(
            terminal_status(Conflict(ConflictKind::Replaced)).name(),
            "replaced"
        );
        assert_eq!(terminal_status(StreamErrorCode(409)).name(), "replaced");
        assert_eq!(
            terminal_status(ConnectFailure(ConnectFailureReason::AccountLocked)).name(),
            "locked"
        );
        assert_eq!(
            terminal_status(ConnectFailure(ConnectFailureReason::TempBanned)).name(),
            "locked"
        );
        assert_eq!(terminal_status(StreamErrorCode(503)).name(), "failed");
    }

    #[test]
    fn resolve_only_unambiguous_registered_recipient() {
        use whatsapp_rust::{
            NodeBuilder,
            wacore::iq::{
                spec::IqSpec,
                usync::{IsOnWhatsAppQueryType, IsOnWhatsAppSpec, IsOnWhatsAppUser},
            },
        };
        let phone = Jid::pn("12025550123");
        let lid = Jid::lid("333333333333333");
        let query = IsOnWhatsAppSpec::new(
            vec![IsOnWhatsAppUser {
                jid: phone.clone(),
                known_lid: None,
            }],
            "lookup",
            IsOnWhatsAppQueryType::Pn,
        );
        let user = NodeBuilder::new("user")
            .attr("jid", phone.clone())
            .children([
                NodeBuilder::new("contact").attr("type", "in").build(),
                NodeBuilder::new("lid").attr("val", lid.clone()).build(),
            ])
            .build();
        let list = NodeBuilder::new("list").children([user]).build();
        let response = NodeBuilder::new("iq")
            .attr("type", "result")
            .children([NodeBuilder::new("usync").children([list]).build()])
            .build();
        let mut rows = query.parse_response(&response.as_node_ref()).unwrap();
        assert_eq!(approved_peer(&phone, &rows), Ok(lid));
        assert!(approved_peer(&Jid::pn("12025550124"), &rows).is_err());
        assert!(approved_peer(&phone, &[rows[0].clone(), rows[0].clone()]).is_err());
        rows[0].is_registered = false;
        assert_eq!(approved_peer(&phone, &rows), Err("recipient_unavailable"));
    }

    #[tokio::test]
    async fn missing_mapping_looks_up_only_the_approved_number_before_an_offer() -> Result {
        let fixture = CallFixture::new().await?;
        let (status, rx) = watch::channel(Status::Connecting);
        let (_write, mic) = async_channel::bounded(1);
        let (speaker, _read) = async_channel::bounded(8);
        // This server rejects all lookup IQs. It must never receive an offer.
        let result = timeout(
            Duration::from_secs(5),
            call(
                fixture.client().clone(),
                Jid::pn("12025550123"),
                mic,
                speaker,
                &status,
                &CancellationToken::new(),
            ),
        )
        .await?;
        assert!(result.is_err());
        assert!(matches!(*rx.borrow(), Status::Failed("lookup_failed")));
        let sent = fixture.outgoing_stanzas()?;
        let mut queries = 0;
        for node in &sent {
            let node = node.as_node_ref();
            let Some(sync) = node.get_optional_child("usync") else {
                continue;
            };
            if sync
                .get_optional_child("query")
                .and_then(|q| q.get_optional_child("contact"))
                .is_none()
            {
                continue;
            }
            queries += 1;
            let users = sync.get_optional_child("list").unwrap().children().unwrap();
            assert_eq!(users.len(), 1);
            assert_eq!(
                users[0]
                    .get_optional_child("contact")
                    .unwrap()
                    .content_bytes(),
                Some("+12025550123".as_bytes())
            );
        }
        assert_eq!(queries, 1);
        assert!(
            !sent
                .iter()
                .any(|node| node.as_node_ref().get_optional_child("offer").is_some())
        );
        fixture.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn reset_released_sqlite_device_for_fresh_pairing() -> Result {
        use whatsapp_rust::store::commands::DeviceCommand;
        let store = SqliteStore::open("file:pairing_test?mode=memory&cache=shared").await?;
        let database = store.database();
        let id = store.device_id();
        let client = Bot::builder().with_backend(store).build().await?.client();
        let phone = Jid::pn("12025550123").with_device(1);
        client
            .persistence_manager()
            .process_command(DeviceCommand::SetId(Some(phone.clone())))
            .await;
        client.persistence_manager().flush().await?;
        release_client(client).await.unwrap();
        let stored = Bot::builder()
            .with_backend(database.store(id))
            .build()
            .await?
            .client();
        assert_eq!(stored.pn(), Some(phone));
        release_client(stored).await.unwrap();
        let reset = database.reset_device(id).await?;
        let fresh = Bot::builder().with_backend(reset).build().await?.client();
        assert!(fresh.pn().is_none());
        release_client(fresh).await.unwrap();
        Ok(())
    }

    #[test]
    fn only_international_phone_destinations() {
        for invalid in [
            "101",
            "+123@s.whatsapp.net",
            "+0100",
            "+1234567891234567",
            "+1",
            "+1 2",
        ] {
            assert!(destination(invalid).is_none());
        }
        assert_eq!(destination("+12025550123"), Some(Jid::pn("12025550123")));
    }

    #[tokio::test]
    async fn outgoing_offer_is_not_pickup_and_cancellation_terminates() -> Result {
        let fixture = CallFixture::new().await?;
        let peer = fixture.cache_peer_phone("12025550123").await;
        let (status, mut rx) = watch::channel(Status::Connecting);
        let stop = CancellationToken::new();
        let (_write, mic) = async_channel::bounded(1);
        let (speaker, _read) = async_channel::bounded(8);
        let sent = |action: &str| {
            fixture
                .outgoing_stanzas()
                .unwrap()
                .iter()
                .any(|n| n.as_node_ref().get_optional_child(action).is_some())
        };
        let cancel = async {
            fixture.next_offer().await.unwrap().complete().unwrap();
            rx.changed().await.unwrap();
            assert_eq!(rx.borrow().name(), "dialing");
            stop.cancel();
        };
        timeout(Duration::from_secs(5), async {
            let (result, ()) = tokio::join!(
                call(fixture.client().clone(), peer, mic, speaker, &status, &stop),
                cancel
            );
            result.unwrap();
        })
        .await?;
        assert_eq!(rx.borrow().name(), "ended");
        assert!(matches!(*rx.borrow(), Status::Ended("sent")));
        assert!(sent("terminate"));
        fixture.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn cancelled_pending_send_never_retries() -> Result {
        let fixture = CallFixture::new().await?;
        let peer = fixture.cache_peer_phone("12025550123").await;
        let (status, _) = watch::channel(Status::Connecting);
        let stop = CancellationToken::new();
        let (write, mic) = async_channel::bounded(1);
        let (speaker, _read) = async_channel::bounded(8);
        let interrupt = async {
            let offer = fixture.next_offer().await.unwrap();
            stop.cancel();
            offer
        };
        let (result, offer) = tokio::join!(
            call(fixture.client().clone(), peer, mic, speaker, &status, &stop),
            interrupt
        );
        result.unwrap();
        // A pending write can still reach the peer. The SDK unregisters
        // the call and closes our media endpoints without retrying it.
        assert!(write.is_closed());
        let _ = offer.complete();
        assert_eq!(
            fixture
                .outgoing_stanzas()?
                .iter()
                .filter(|n| n.as_node_ref().get_optional_child("offer").is_some())
                .count(),
            1
        );
        fixture.shutdown().await?;
        Ok(())
    }
}

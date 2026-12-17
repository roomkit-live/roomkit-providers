//! Linked `WhatsApp` devices, messaging and voice calls.
//!
//! Open a [`Session`] to link a device, operate a line once, or run a text
//! service. Each device holds its own lock until the worker finishes.
//! Dropping a session requests cancellation, including during setup.
mod contacts;
mod groups;
mod hangup;
mod incoming;
mod text;

use std::{
    fs::File,
    path::Path,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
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
    wacore::types::call::IncomingCall,
    wacore::types::events::ConnectFailureReason,
};

pub use groups::{Group, GroupMetadata, GroupParticipant};
pub use text::{ButtonAction, GroupContext, IncomingText, PendingMedia, PendingText, TextOptions};

/// Errors returned before an operation is accepted. Later failures are
/// reported by [`Session::failure`] or [`PendingText::poll`].
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The request is invalid for this operation.
    #[error("{0}")]
    Invalid(&'static str),
    /// The device or operation is unavailable.
    #[error("{0}")]
    Unavailable(&'static str),
    /// Opening the device lock or starting the worker failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

const FRAME_BYTES: usize = 960 * 2;

enum Operation {
    Connect(Option<String>),
    Unlink { account: String, local_only: bool },
}

enum Target {
    Dial(Jid),
    Answer(Box<IncomingCall>),
}

enum Command {
    Call(Target),
    SendText(text::Request),
    LoadContacts,
    ListGroups,
    GroupMetadata(Jid),
}

enum Status {
    Connecting,
    Qr(String, Instant),
    Ready(String),
    Contacts(Vec<(String, String)>),
    Groups(Vec<Group>),
    GroupMetadata(GroupMetadata),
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
            Self::Qr(_, expiry) if *expiry > Instant::now() => "qr",
            Self::Connecting | Self::Qr(..) => "connecting",
            Self::Ready(_) => "ready",
            Self::Contacts(_) => "contacts",
            Self::Groups(_) => "groups",
            Self::GroupMetadata(_) => "group_metadata",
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

/// An owned device link, single operation, or line borrowed from a text session.
pub struct Session {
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
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "Unknown SDK failures must never revoke a device"
    )]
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

// A clean shutdown alone says nothing about whether WhatsApp removed the
// companion. Only the server's acknowledgment allows a normal local reset.
async fn deregister(client: &Arc<Client>) -> Result<(), ()> {
    let report = timeout(Duration::from_secs(20), client.logout())
        .await
        .map_err(|_| ())?;
    if matches!(
        report.deregistration,
        whatsapp_rust::DeregistrationOutcome::Confirmed
    ) {
        Ok(())
    } else {
        Err(())
    }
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

    async fn unlink(self, path: &str, account: &str, local_only: bool) -> Result<(), ()> {
        let store = SqliteStore::open(path).await.map_err(|_| ())?;
        let database = store.database();
        let id = store.device_id();
        let bot = self.build(store, false).await?;
        let client = bot.client();
        // Check the stored identity before connecting, even when the UI marker
        // still matches. A local retry can finish an interrupted reset.
        if self.stop.is_cancelled()
            || client
                .pn()
                .map_or(!local_only, |pn| pn.user.as_str() != account)
        {
            return Err(());
        }
        if local_only {
            drop(bot);
        } else {
            let mut driver = bot.spawn();
            let ready = tokio::select! {
                biased;
                () = self.stop.cancelled() => false,
                _ = &mut driver => false,
                ready = client.wait_for_session_ready(Duration::from_secs(15)) => ready.is_ok(),
            };
            if !ready
                || self.stop.is_cancelled()
                || client.pn().is_none_or(|pn| pn.user.as_str() != account)
            {
                drop(timeout(Duration::from_secs(8), client.shutdown()).await);
                return Err(());
            }
            // logout shuts down the client. Join the driver before fencing writes.
            deregister(&client).await?;
            drop(timeout(Duration::from_secs(8), driver).await);
        }
        release_client(client).await?;
        database.reset_device(id).await.map_err(|_| ())?;
        self.status.send_replace(Status::Closed);
        Ok(())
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
                client.subscribe_handler(Arc::<text::Inbox>::clone(&service.inbox))
            });
            let mut driver = bot.spawn();
            let stop = self.stop.child_token();
            let outcome = {
                let service = self.serve(Arc::clone(&client), account.as_deref(), &stop);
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
            () = stop.cancelled() => return Ok(()),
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
        self.use_line(client, account, stop, None).await
    }

    async fn use_line(
        &mut self,
        client: Arc<Client>,
        account: &str,
        stop: &CancellationToken,
        inbox: Option<&text::Inbox>,
    ) -> Result<(), ()> {
        self.status.send_replace(Status::Ready(account.to_owned()));
        let command = tokio::select! {
            biased;
            () = stop.cancelled() => return Ok(()),
            target = &mut self.command => target.map_err(|_| ())?,
        };
        if !client.is_session_ready() || client.pn().is_none_or(|pn| pn.user.as_str() != account) {
            return Err(());
        }
        match command {
            Command::SendText(request) => {
                request.dispatch(&client, account, stop, inbox).await;
                Ok(())
            }
            Command::LoadContacts => {
                let rows = contacts::snapshot(&client).await?;
                self.status.send_replace(Status::Contacts(rows));
                Ok(())
            }
            Command::ListGroups => {
                let rows = stop
                    .run_until_cancelled(groups::list(&client))
                    .await
                    .ok_or(())??;
                self.status.send_replace(Status::Groups(rows));
                Ok(())
            }
            Command::GroupMetadata(jid) => {
                let group = stop
                    .run_until_cancelled(groups::metadata(&client, &jid))
                    .await
                    .ok_or(())??;
                self.status.send_replace(Status::GroupMetadata(group));
                Ok(())
            }
            Command::Call(peer) => {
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
fn call_failure(error: &CallError) -> &'static str {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "Only expose known stable, non-sensitive error codes"
    )]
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
    peer: Target,
    mic: async_channel::Receiver<Vec<i16>>,
    speaker: async_channel::Sender<Vec<i16>>,
    status: &watch::Sender<Status>,
    stop: &CancellationToken,
) -> Result<(), ()> {
    let voip = client.voip();
    let incoming = matches!(peer, Target::Answer(_));
    let setup = async {
        match peer {
            Target::Dial(peer) => {
                let resolved = resolve_peer(&client, &peer).await?;
                voip.call(&resolved).audio_opus(mic, speaker).start().await
            }
            Target::Answer(offer) => {
                Box::pin(voip.accept(&offer).audio_opus(mic, speaker).start()).await
            }
        }
        .map_err(|error| call_failure(&error))
    };
    let handle = tokio::select! {
        biased;
        () = stop.cancelled() => return Ok(()),
        result = setup => result.map_err(|code| {
            status.send_replace(Status::Failed(code));
        })?,
    };
    status.send_replace(Status::Dialing);
    // Sending an offer is not pickup. A single device rejecting an offer
    // doesn't imply that all the recipient's devices rejected the call.
    let mut answered = false;
    let termination = loop {
        tokio::select! {
            () = stop.cancelled() => {
                break hangup::terminate(&client, &handle, answered || handle.media_connected()).await;
            }
            () = handle.wait_ended() => break "already_ended",
            () = sleep(Duration::from_millis(20)), if !answered || incoming => {
                if incoming && handle.group_state().is_some() {
                    break hangup::terminate(&client, &handle, true).await;
                }
                if !answered && handle.media_connected() {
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

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("state", &self.state())
            .finish_non_exhaustive()
    }
}

impl Session {
    /// Link a device with `account = None` or restore the specified account.
    /// Set `text_groups` to `Some(false)` for private texts, `Some(true)` to also
    /// accept groups, or `None` for a single outbound operation.
    ///
    /// # Errors
    /// Returns an error for an invalid mode, an unavailable directory or a busy device.
    pub fn new(
        directory: &Path,
        account: Option<String>,
        device_name: &str,
        text_groups: Option<bool>,
    ) -> Result<Self, Error> {
        Self::open(
            directory,
            account,
            device_name,
            text_groups.map(|groups| TextOptions {
                groups,
                ..TextOptions::default()
            }),
        )
    }

    /// Open a session with explicit text options. Use `None` for pairing or
    /// a single outgoing operation without a message subscription.
    ///
    /// # Errors
    /// Returns an error for an invalid mode, an unavailable directory or a busy device.
    pub fn open(
        directory: &Path,
        account: Option<String>,
        device_name: &str,
        text: Option<TextOptions>,
    ) -> Result<Self, Error> {
        if text.is_some() && account.is_none() {
            return Err(Error::Invalid("Link WhatsApp before enabling text"));
        }
        Self::start(directory, Operation::Connect(account), device_name, text)
    }

    /// Remove this companion device from `WhatsApp` and reset its SQLite identity.
    /// Only use `local_only` when the user explicitly chose to skip deregistration.
    ///
    /// # Errors
    /// Returns an error for an invalid account, missing store or busy device.
    /// Wait for a finished session in the closed state before starting pairing.
    pub fn unlink(
        directory: &Path,
        account: String,
        device_name: &str,
        local_only: bool,
    ) -> Result<Self, Error> {
        let store = directory.join("device.db");
        if destination(&format!("+{account}")).is_none()
            || directory.is_symlink()
            || store.is_symlink()
            || !store.is_file()
        {
            return Err(Error::Invalid("Invalid WhatsApp device"));
        }
        Self::start(
            directory,
            Operation::Unlink {
                account,
                local_only,
            },
            device_name,
            None,
        )
    }

    fn start(
        directory: &Path,
        operation: Operation,
        device_name: &str,
        text: Option<TextOptions>,
    ) -> Result<Self, Error> {
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("session.lock"))?;
        lock.try_lock()
            .map_err(|_| Error::Unavailable("WhatsApp session in use"))?;
        let path = directory
            .join("device.db")
            .into_os_string()
            .into_string()
            .map_err(|_| Error::Invalid("Invalid device path"))?;
        let (mut session, mut worker) = Self::channels(
            matches!(operation, Operation::Connect(Some(_))) && text.is_none(),
            CancellationToken::new(),
        );
        worker.device_name = device_name.into();
        if let Some(options) = text {
            let (endpoint, service) = text::open(options);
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
                        let result = match operation {
                            Operation::Connect(account) => {
                                runtime.block_on(worker.run(&path, account))
                            }
                            Operation::Unlink {
                                account,
                                local_only,
                            } => runtime.block_on(worker.unlink(&path, &account, local_only)),
                        };
                        runtime.shutdown_timeout(Duration::from_secs(2));
                        result
                    });
                finish(&tx, result);
            })?;
        session.worker = Some(worker);
        Ok(session)
    }

    /// Whether an operation is using this text session's line.
    pub fn line_busy(&self) -> bool {
        self.text.as_ref().is_some_and(text::Endpoint::line_busy)
    }

    /// Borrow a line without stopping the text service.
    ///
    /// # Errors
    /// Returns an error if the service is unavailable or the line is busy.
    pub fn open_line(&self) -> Result<Self, Error> {
        if self.stop.is_cancelled() {
            return Err(Error::Unavailable("WhatsApp session closing"));
        }
        let text = self.messaging()?;
        let (session, worker) = Self::channels(true, self.stop.child_token());
        text.lend(worker)?;
        Ok(session)
    }

    /// Start listening for direct voice offers and read the next ticket and
    /// caller (E.164 or LID). Reading again discards the previous offer.
    ///
    /// # Errors
    /// Returns an error outside a messaging session.
    pub fn read_call(&self) -> Result<Option<(u64, String)>, Error> {
        let text = self.messaging()?;
        if self.state() != "ready" || self.stop.is_cancelled() {
            return Ok(None);
        }
        Ok(text.offers.read(text.line_busy()))
    }

    /// Read one diagnostic code without consuming an offer or exposing a caller.
    ///
    /// # Errors
    /// Returns an error outside a messaging session.
    pub fn read_call_event(&self) -> Result<Option<&'static str>, Error> {
        Ok(self.messaging()?.offers.read_event())
    }

    /// Accept just the offer authorized by the caller on this text connection.
    ///
    /// # Errors
    /// Returns an error if the ticket expired or the line is unavailable.
    pub fn answer_call(&self, ticket: u64) -> Result<Self, Error> {
        if self.state() != "ready" {
            return Err(Error::Unavailable("WhatsApp not ready"));
        }
        let offer = self.messaging()?.offers.take(ticket)?;
        let line = self.open_line()?;
        // use_line verifies the account and connection before handling the command.
        line.queue(Command::Call(Target::Answer(offer)))?;
        Ok(line)
    }

    /// Take the next received text, if any.
    ///
    /// # Errors
    /// Returns an error if the inbox is unavailable.
    pub fn read_text(&self) -> Result<Option<IncomingText>, Error> {
        if self.state() == "reconnecting" {
            return Ok(None);
        }
        self.messaging()?.read()
    }

    /// Download one recently read group photo or voice note through this session.
    ///
    /// # Errors
    /// Returns an error for an unknown attachment or unavailable service.
    pub fn download_group_media(
        &self,
        chat: &str,
        sender: &str,
        id: &str,
        kind: &str,
    ) -> Result<PendingMedia, Error> {
        self.messaging()?.download(false, chat, sender, id, kind)
    }

    /// Download a recently read incoming one-to-one attachment after authorizing the sender.
    ///
    /// # Errors
    /// Returns an error for an unknown attachment or unavailable service.
    pub fn download_private_media(
        &self,
        chat: &str,
        sender: &str,
        id: &str,
        kind: &str,
    ) -> Result<PendingMedia, Error> {
        self.messaging()?.download(true, chat, sender, id, kind)
    }

    /// Submit a message to the running text service.
    ///
    /// # Errors
    /// Returns an error if the recipient or body is invalid or the outbox is unavailable.
    pub fn send_text(&self, to: &str, body: String) -> Result<PendingText, Error> {
        self.messaging()?.submit(to, body)
    }

    /// Encode and send up to 120 seconds of mono PCM16LE as a private voice note.
    /// Supported sample rates in Hz are 8000, 12000, 16000, 24000 and 48000.
    ///
    /// # Errors
    /// Returns an error for invalid audio, a non-user address or an unavailable session.
    pub fn send_voice_note(
        &self,
        to: &str,
        pcm: &[u8],
        sample_rate: u32,
    ) -> Result<PendingText, Error> {
        self.messaging()?.voice_note(to, pcm, sample_rate)
    }

    /// Start or stop the recording indicator for a private chat.
    ///
    /// # Errors
    /// Returns an error for a non-user address or an unavailable session.
    pub fn send_recording(&self, to: &str, is_recording: bool) -> Result<PendingText, Error> {
        self.messaging()?.send_recording(to, is_recording)
    }

    /// Reply in place to a recent group text read from this session.
    /// Use the original chat, raw sender JID and message ID from [`IncomingText`].
    ///
    /// # Errors
    /// Returns an error for an unknown quote, empty reply or unavailable service.
    pub fn reply_text(
        &self,
        chat: &str,
        sender: &str,
        id: &str,
        body: String,
    ) -> Result<PendingText, Error> {
        self.messaging()?.reply(chat, sender, id, body)
    }

    /// Send a direct message with up to three (label, callback data) reply buttons.
    ///
    /// # Errors
    /// Returns an error for an invalid address, invalid buttons or an unavailable text session.
    pub fn send_buttons(
        &self,
        to: &str,
        body: String,
        buttons: Vec<(String, String)>,
    ) -> Result<PendingText, Error> {
        self.send_card(
            to,
            body,
            buttons
                .into_iter()
                .map(|(label, data)| (label, ButtonAction::Reply(data)))
                .collect(),
        )
    }

    /// Send one direct message with up to three reply or web link buttons.
    ///
    /// # Errors
    /// Returns an error for an invalid recipient, action or unavailable session.
    pub fn send_card(
        &self,
        to: &str,
        body: String,
        buttons: Vec<(String, ButtonAction)>,
    ) -> Result<PendingText, Error> {
        self.messaging()?.buttons(to, body, buttons)
    }

    /// Send a composing or paused chat state. A successful local write
    /// returns `("sent", None)` without waiting for a message acknowledgement.
    ///
    /// # Errors
    /// Returns an error for an invalid recipient or unavailable text session.
    pub fn send_typing(&self, to: &str, is_typing: bool) -> Result<PendingText, Error> {
        self.messaging()?.send_typing(to, is_typing)
    }

    /// Ask one single-choice question in the linked account's own chat.
    ///
    /// # Errors
    /// Returns an error for invalid options or an unavailable self-chat.
    pub fn send_self_poll(
        &self,
        question: String,
        choices: Vec<String>,
    ) -> Result<PendingText, Error> {
        self.messaging()?.self_poll(question, choices)
    }

    /// React to a recent group text read from this session. An empty emoji removes it.
    ///
    /// # Errors
    /// Returns an error for an unknown message, invalid reaction or unavailable service.
    pub fn react_to_group(
        &self,
        chat: &str,
        sender: &str,
        id: &str,
        emoji: String,
    ) -> Result<PendingText, Error> {
        self.messaging()?.react_to_group(chat, sender, id, emoji)
    }

    /// React to a recently read, live inbound private message. An empty emoji removes it.
    ///
    /// # Errors
    /// Returns an error for an unknown message, invalid reaction or unavailable service.
    pub fn react_to_private(
        &self,
        chat: &str,
        sender: &str,
        id: &str,
        emoji: String,
    ) -> Result<PendingText, Error> {
        self.messaging()?.react_to_private(chat, sender, id, emoji)
    }

    /// React to a message in the linked account's own chat.
    ///
    /// # Errors
    /// Returns an error for an invalid target or an unavailable self-chat.
    pub fn react_to_self(&self, id: &str, emoji: String) -> Result<PendingText, Error> {
        self.messaging()?.react(id, emoji)
    }

    /// Current operation state, including reconnects and expired QR codes.
    pub fn state(&self) -> &'static str {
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
                "closed"
                    | "ended"
                    | "unlinked"
                    | "contacts"
                    | "groups"
                    | "group_metadata"
                    | "locked"
                    | "replaced"
            )
        {
            return "failed";
        }
        state
    }

    /// Result of the local termination request, if available.
    pub fn hangup_status(&self) -> Option<&'static str> {
        if let Status::Ended(status) = &*self.status.borrow() {
            Some(status)
        } else {
            None
        }
    }

    /// Stable failure code without account or message data.
    pub fn failure(&self) -> Option<&'static str> {
        match &*self.status.borrow() {
            Status::Failed(code) => Some(code),
            Status::Unlinked => Some("unlinked"),
            Status::Locked => Some("locked"),
            Status::Replaced => Some("replaced"),
            Status::Connecting
            | Status::Qr(..)
            | Status::Ready(_)
            | Status::Contacts(_)
            | Status::Groups(_)
            | Status::GroupMetadata(_)
            | Status::Dialing
            | Status::Answered
            | Status::Ended(_)
            | Status::Closed => None,
        }
    }

    /// Whether the worker has released the session.
    pub fn finished(&self) -> bool {
        match &self.worker {
            Some(thread) => thread.is_finished(),
            // A borrowed line's only sender belongs to its operation.
            None => self.status.has_changed().is_err(),
        }
    }

    /// Payload of the current unexpired QR code. Treat it as a credential.
    pub fn qr(&self) -> Option<String> {
        if let Status::Qr(code, expiry) = &*self.status.borrow()
            && *expiry > Instant::now()
        {
            Some(code.clone())
        } else {
            None
        }
    }

    /// Phone number of the linked account once ready.
    pub fn account(&self) -> Option<String> {
        if let Status::Ready(phone) = &*self.status.borrow() {
            Some(phone.clone())
        } else {
            None
        }
    }

    // An outbound-only operation on an ordinary restored session. No
    // subscription to Event::Messages and no long-lived text service.
    /// Send one private text without subscribing to incoming messages.
    ///
    /// # Errors
    /// Returns an error if the number or body is invalid or the line is unavailable.
    pub fn send_text_once(&self, number: &str, body: String) -> Result<PendingText, Error> {
        let peer = destination(number).ok_or(Error::Invalid("Expected E.164"))?;
        let (request, pending) = text::Request::new(peer, body)?;
        self.send(Command::SendText(request))?;
        Ok(pending)
    }

    /// Place one audio call to an international number in E.164 format.
    ///
    /// # Errors
    /// Returns an error if the number is invalid or the line is unavailable.
    pub fn dial(&self, number: &str) -> Result<(), Error> {
        let peer = destination(number).ok_or(Error::Invalid("Expected E.164"))?;
        self.send(Command::Call(Target::Dial(peer)))
    }

    /// Request a snapshot of saved contacts with routable numbers.
    ///
    /// # Errors
    /// Returns an error if the operation is unavailable.
    pub fn load_contacts(&self) -> Result<(), Error> {
        self.send(Command::LoadContacts)
    }

    /// Return the contact snapshot once the worker has exited.
    pub fn contacts(&self) -> Option<Vec<(String, String)>> {
        if let Status::Contacts(rows) = &*self.status.borrow()
            && self.finished()
        {
            Some(rows.clone())
        } else {
            None
        }
    }

    /// Queue 60 ms of mono PCM16 little-endian audio at 16 kHz. Returns false if full.
    ///
    /// # Errors
    /// Returns an error if the frame has the wrong length.
    pub fn write(&self, pcm: &[u8]) -> Result<bool, Error> {
        if pcm.len() != FRAME_BYTES {
            return Err(Error::Invalid("Expected 60 ms of mono PCM16 at 16 kHz"));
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

    /// Take the next available little-endian PCM16 audio frame.
    pub fn read(&self) -> Option<Vec<u8>> {
        let samples = self.speaker.try_recv().ok()?;
        let bytes: Vec<u8> = samples.into_iter().flat_map(i16::to_le_bytes).collect();
        Some(bytes)
    }

    /// Request cancellation. Poll [`Self::finished`] before reusing the device.
    pub fn close(&self) {
        self.stop.cancel();
    }
}

fn finish(tx: &watch::Sender<Status>, result: Result<(), ()>) {
    tx.send_modify(|state| {
        if matches!(
            state,
            Status::Contacts(_) | Status::Groups(_) | Status::GroupMetadata(_)
        ) && result.is_ok()
        {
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
                    Status::Contacts(_)
                    | Status::Groups(_)
                    | Status::GroupMetadata(_)
                    | Status::Ended(_)
                    | Status::Unlinked
                    | Status::Locked
                    | Status::Replaced
                    | Status::Failed(_)
                    | Status::Closed => "worker_failed",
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

    fn messaging(&self) -> Result<&text::Endpoint, Error> {
        self.text
            .as_ref()
            .filter(|_| self.state() == "ready" && !self.stop.is_cancelled())
            .ok_or(Error::Unavailable("WhatsApp text is not ready"))
    }

    fn send(&self, command: Command) -> Result<(), Error> {
        if self.state() != "ready" || self.stop.is_cancelled() {
            return Err(Error::Unavailable("WhatsApp not ready"));
        }
        self.queue(command)
    }

    fn queue(&self, command: Command) -> Result<(), Error> {
        self.command
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
            .and_then(|tx| tx.send(command).ok())
            .ok_or(Error::Unavailable("WhatsApp session already used"))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.close();
    }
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
                Arc::clone(fixture.client()),
                Target::Dial(Jid::pn("12025550123")),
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

    #[tokio::test]
    async fn refused_unlink_is_not_a_successful_shutdown() -> Result {
        // The fixture refuses unsupported IQ requests with a synthetic 503.
        let fixture = CallFixture::new().await?;
        let identity = fixture.client().pn().unwrap();
        assert!(deregister(fixture.client()).await.is_err());
        let requests = fixture.outgoing_stanzas()?;
        let mut removals = requests.iter().filter_map(|node| {
            node.as_node_ref()
                .get_optional_child("remove-companion-device")
                .and_then(|child| child.attrs().optional_jid("jid"))
        });
        assert_eq!(removals.next(), Some(identity));
        assert!(removals.next().is_none());
        fixture.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn unlink_checks_identity_before_reset_and_never_pairs() -> Result {
        use whatsapp_rust::store::commands::DeviceCommand;
        let path = "file:unlink_test?mode=memory&cache=shared";
        let store = SqliteStore::open(path).await?;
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

        for local_only in [false, true] {
            let (_session, worker) = Session::channels(false, CancellationToken::new());
            assert!(
                worker
                    .unlink(path, "12025550124", local_only)
                    .await
                    .is_err()
            );
        }
        let stored = Bot::builder()
            .with_backend(database.store(id))
            .build()
            .await?
            .client();
        assert_eq!(stored.pn(), Some(phone));
        release_client(stored).await.unwrap();
        let (_session, worker) = Session::channels(false, CancellationToken::new());
        worker.unlink(path, "12025550123", true).await.unwrap();
        let fresh = Bot::builder()
            .with_backend(database.store(id))
            .build()
            .await?
            .client();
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
                call(
                    Arc::clone(fixture.client()),
                    Target::Dial(peer),
                    mic,
                    speaker,
                    &status,
                    &stop
                ),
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
            call(
                Arc::clone(fixture.client()),
                Target::Dial(peer),
                mic,
                speaker,
                &status,
                &stop
            ),
            interrupt
        );
        result.unwrap();
        // A pending write can still reach the peer. The SDK unregisters
        // the call and closes our media endpoints without retrying it.
        assert!(write.is_closed());
        drop(offer.complete());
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

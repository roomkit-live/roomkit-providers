//! Device ownership from the exclusive file lock through SDK shutdown.
//! Pairing can replace a revoked identity. Restoring and unlinking a device
//! must match the existing account before making a connection.
use std::{
    fs::File,
    path::Path,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use whatsapp_rust::{
    PresencePolicy,
    prelude::{Bot, BotRunOutcome, Client, RunCompletionReason, SqliteStore},
    wacore::store::DevicePropsOverride,
};

use crate::{
    Error, Session, Status, TextOptions, Worker,
    address::destination,
    status::{finish, terminal_status},
    text,
};

enum Operation {
    Pair,
    Restore {
        account: String,
        text: Option<TextOptions>,
    },
    Unlink {
        account: String,
        local_only: bool,
    },
}

impl Operation {
    fn channels(&self, device_name: &str) -> (Session, Worker) {
        let one_shot = matches!(self, Self::Restore { text: None, .. });
        let (mut session, mut worker) = Session::channels(one_shot, CancellationToken::new());
        worker.device_name = device_name.into();
        if let Self::Restore {
            text: Some(options),
            ..
        } = self
        {
            let (endpoint, service) = text::open(*options);
            session.text = Some(endpoint);
            worker.text = Some(service);
        }
        (session, worker)
    }

    fn execute(self, worker: Worker, path: &str) -> Result<(), ()> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_stack_size(8 << 20)
            .enable_all()
            .build()
            .map_err(|_| ())?;
        let result = match self {
            Self::Pair => runtime.block_on(worker.run(path, None)),
            Self::Restore { account, .. } => runtime.block_on(worker.run(path, Some(account))),
            Self::Unlink {
                account,
                local_only,
            } => runtime.block_on(worker.unlink(path, &account, local_only)),
        };
        runtime.shutdown_timeout(Duration::from_secs(2));
        result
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
        let operation = match (account, text) {
            (None, None) => Operation::Pair,
            (Some(account), text) => Operation::Restore { account, text },
            (None, Some(_)) => return Err(Error::Invalid("Link WhatsApp before enabling text")),
        };
        Self::start(directory, operation, device_name)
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
        )
    }

    fn start(directory: &Path, operation: Operation, device_name: &str) -> Result<Self, Error> {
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
        let (mut session, worker) = operation.channels(device_name);
        let tx = worker.status.clone();
        let worker = thread::Builder::new()
            .name("whatsapp".into())
            .stack_size(8 << 20)
            .spawn(move || {
                let _lock = lock;
                let result = operation.execute(worker, &path);
                finish(&tx, result);
            })?;
        session.worker = Some(worker);
        Ok(session)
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
}

#[cfg(test)]
mod tests;

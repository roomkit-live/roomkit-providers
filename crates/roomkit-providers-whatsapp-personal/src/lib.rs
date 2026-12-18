//! Linked `WhatsApp` devices, messaging and direct audio/video calls.
//!
//! Open a [`Session`] to link a device, operate a line once, or run a text
//! service. Each device holds its own lock until the worker finishes.
//! Dropping a session requests cancellation, including during setup.
mod address;
mod calls;
mod contacts;
mod device;
mod groups;
mod hangup;
mod incoming;
mod status;
mod text;
mod video;

use std::{
    sync::{Arc, Mutex, OnceLock},
    thread,
    time::Duration,
};

use tokio::sync::{oneshot, watch};
use tokio_util::sync::CancellationToken;
use whatsapp_rust::{
    async_channel,
    prelude::{Client, Jid},
};

pub use groups::{Group, GroupMetadata, GroupParticipant};
use status::Status;
pub use text::{ButtonAction, GroupContext, IncomingText, PendingMedia, PendingText, TextOptions};
pub use video::VideoFrame;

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

enum Command {
    Call(calls::Target, Option<video::Ports>),
    SendText(text::Request),
    LoadContacts,
    ListGroups,
    GroupMetadata(Jid),
}

/// An owned device link, single operation, or line borrowed from a text session.
pub struct Session {
    status: watch::Receiver<Status>,
    command: Mutex<Option<oneshot::Sender<Command>>>,
    mic: async_channel::Sender<Vec<i16>>,
    speaker: async_channel::Receiver<Vec<i16>>,
    video: OnceLock<video::Video>,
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

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("state", &self.state())
            .finish_non_exhaustive()
    }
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
            video: OnceLock::new(),
            stop,
            worker: None,
            text: None,
        };
        (session, worker)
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

    /// Whether the worker has released the session.
    pub fn finished(&self) -> bool {
        match &self.worker {
            Some(thread) => thread.is_finished(),
            // A borrowed line's only sender belongs to its operation.
            None => self.status.has_changed().is_err(),
        }
    }

    /// Request cancellation. Poll [`Self::finished`] before reusing the device.
    pub fn close(&self) {
        self.stop.cancel();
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

fn ready_for(client: &Client, account: &str) -> bool {
    client.is_session_ready() && client.pn().is_some_and(|pn| pn.user.as_str() == account)
}

impl Worker {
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
        if !ready_for(&client, account) {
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
            Command::Call(peer, video) => {
                Box::pin(calls::call(
                    client,
                    peer,
                    self.mic.clone(),
                    self.speaker.clone(),
                    video,
                    &self.status,
                    stop,
                ))
                .await
            }
        }
    }
}

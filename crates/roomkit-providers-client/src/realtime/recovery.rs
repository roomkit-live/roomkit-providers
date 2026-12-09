//! Another socket in place of the one a session lost, and what waits for it.
use super::{Protocol, Result, Socket};
use std::{collections::VecDeque, pin::Pin, time::Duration};
use tokio::sync::oneshot;

/// The next socket of a session, its setup acknowledged by the vendor.
pub type Reopening = Pin<Box<dyn Future<Output = Result<Socket>> + Send>>;

/// Sockets opened in a row without the conversation moving on, after which the
/// session ends.
const ATTEMPTS: u32 = 5;
/// How long each one has to be acknowledged.
const TIMEOUT: Duration = Duration::from_secs(5);
/// Microphone blocks kept between two sockets: ten seconds of 20 ms blocks.
const KEPT_AUDIO: usize = 500;

/// An action sent between two sockets, with its caller when it still waits.
pub(super) struct Deferred<A>(pub(super) A, pub(super) Option<oneshot::Sender<Result<()>>>);

pub(super) struct Recovery<A> {
    reopening: Option<Reopening>,
    attempts: u32,
    pub(super) deferred: VecDeque<Deferred<A>>,
}
impl<A> Default for Recovery<A> {
    fn default() -> Self {
        Self {
            reopening: None,
            attempts: 0,
            deferred: VecDeque::new(),
        }
    }
}
impl<A> Recovery<A> {
    pub(super) fn under_way(&self) -> bool {
        self.reopening.is_some()
    }

    /// The conversation moved on: the next loss is a first one.
    pub(super) fn succeeded(&mut self) {
        self.attempts = 0;
    }

    /// Opens another socket, at once the first time, then later and later.
    ///
    /// # Errors
    /// Returns `cause` when the session cannot go on.
    pub(super) fn begin(
        &mut self,
        protocol: &mut impl Protocol<Action = A>,
        code: Option<u16>,
        cause: roomkit::ChannelError,
    ) -> Result<()> {
        if self.attempts == ATTEMPTS {
            return Err(cause);
        }
        let Some(open) = protocol.reopen(code) else {
            return Err(cause);
        };
        let delay = match self.attempts {
            0 => Duration::ZERO,
            n => Duration::from_millis(250) * 2_u32.pow(n),
        };
        self.attempts += 1;
        self.reopening = Some(Box::pin(async move {
            tokio::time::sleep(delay).await;
            tokio::time::timeout(TIMEOUT, open).await?
        }));
        Ok(())
    }

    /// The next socket; never, while the session has one.
    pub(super) async fn opened(&mut self) -> Result<Socket> {
        let Some(reopening) = &mut self.reopening else {
            return std::future::pending().await;
        };
        let opened = reopening.await;
        self.reopening = None;
        opened
    }

    /// Keeps `action` for the next socket. Audio answers its caller now, so
    /// that the microphone goes on, and past its limit loses its oldest block.
    pub(super) fn defer(&mut self, action: A, caller: oneshot::Sender<Result<()>>, audio: bool) {
        if !audio {
            self.deferred.push_back(Deferred(action, Some(caller)));
            return;
        }
        let block = |deferred: &Deferred<A>| deferred.1.is_none();
        if self.deferred.iter().filter(|d| block(d)).count() == KEPT_AUDIO
            && let Some(oldest) = self.deferred.iter().position(block)
        {
            self.deferred.remove(oldest);
        }
        let _sent = caller.send(Ok(()));
        self.deferred.push_back(Deferred(action, None));
    }
}

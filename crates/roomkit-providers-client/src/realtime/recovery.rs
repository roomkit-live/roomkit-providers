//! Another socket in place of the one a session lost, and what waits for it.
use super::{COMMAND_CAPACITY, Protocol, Result, Socket, Transport};
use std::{collections::VecDeque, pin::Pin, time::Duration};
use tokio::sync::oneshot;

/// The next socket of a session, its setup acknowledged by the vendor.
pub type Reopening<S = Socket> = Pin<Box<dyn Future<Output = Result<S>> + Send>>;

/// Sockets opened in a row without the conversation moving on, after which the
/// session ends.
const ATTEMPTS: u32 = 5;
/// How long each one has to be acknowledged.
const TIMEOUT: Duration = Duration::from_secs(5);
/// Microphone blocks kept between two sockets: ten seconds of 20 ms blocks.
const KEPT_AUDIO: usize = 500;

/// An action sent between two sockets, with its caller when it still waits.
pub(super) struct Deferred<A>(pub(super) A, pub(super) Option<oneshot::Sender<Result<()>>>);

pub(super) struct Recovery<A, S = Socket> {
    reopening: Option<Reopening<S>>,
    attempts: u32,
    audio_blocks: usize,
    deferred: VecDeque<Deferred<A>>,
}
impl<A, S> Default for Recovery<A, S> {
    fn default() -> Self {
        Self {
            reopening: None,
            attempts: 0,
            audio_blocks: 0,
            deferred: VecDeque::new(),
        }
    }
}
impl<A, S: Transport> Recovery<A, S> {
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
        protocol: &mut impl Protocol<S, Action = A>,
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
    pub(super) async fn opened(&mut self) -> Result<S> {
        let Some(reopening) = &mut self.reopening else {
            return std::future::pending().await;
        };
        let opened = reopening.await;
        self.reopening = None;
        opened
    }

    /// Remove a single action for replay. If the socket fails again the
    /// remaining actions still count towards their respective limits.
    pub(super) fn pop_front(&mut self) -> Option<Deferred<A>> {
        let next = self.deferred.pop_front()?;
        if next.1.is_none() {
            self.audio_blocks -= 1;
        }
        Some(next)
    }

    /// Keeps `action` for the next socket. Audio answers its caller now, so
    /// that the microphone goes on, and past its limit loses its oldest block.
    pub(super) fn defer(&mut self, action: A, caller: oneshot::Sender<Result<()>>, audio: bool) {
        if !audio {
            if self.deferred.len() - self.audio_blocks >= COMMAND_CAPACITY {
                let _sent = caller.send(Err("realtime reconnect command queue full".into()));
                return;
            }
            self.deferred.push_back(Deferred(action, Some(caller)));
            return;
        }
        if self.audio_blocks == KEPT_AUDIO
            && let Some(oldest) = self.deferred.iter().position(|d| d.1.is_none())
        {
            self.deferred.remove(oldest);
            self.audio_blocks -= 1;
        }
        self.audio_blocks += 1;
        let _sent = caller.send(Ok(()));
        self.deferred.push_back(Deferred(action, None));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconnect_bounds_commands_and_audio_independently_across_partial_replay() {
        let mut recovery: Recovery<_> = Recovery::default();
        let mut enqueue = |action, audio| {
            let (send, recv) = oneshot::channel();
            recovery.defer(action, send, audio);
            recv
        };
        let mut callers = vec![enqueue(0, false)];
        for block in 1..=KEPT_AUDIO + 1 {
            enqueue(block, true).try_recv().unwrap().unwrap();
            if block < COMMAND_CAPACITY {
                callers.push(enqueue(block, false));
            }
        }
        let error = enqueue(999, false).try_recv().unwrap().unwrap_err();
        assert!(error.to_string().contains("queue full"));
        for caller in &mut callers {
            assert!(matches!(
                caller.try_recv(),
                Err(oneshot::error::TryRecvError::Empty)
            ));
        }
        // The oldest audio block was evicted, keeping the two commands around it.
        for action in [0, 1] {
            let Deferred(value, reply) = recovery.pop_front().unwrap();
            assert_eq!(value, action);
            reply.unwrap().send(Ok(())).unwrap();
            callers[action].try_recv().unwrap().unwrap();
        }
        let (send, mut recv) = oneshot::channel();
        recovery.defer(999, send, false);
        for block in 2..=KEPT_AUDIO + 1 {
            assert!(matches!(recovery.pop_front(), Some(Deferred(n, None)) if n == block));
            if block < COMMAND_CAPACITY {
                assert!(matches!(recovery.pop_front(), Some(Deferred(n, Some(_))) if n == block));
            }
        }
        let Deferred(999, Some(reply)) = recovery.pop_front().unwrap() else {
            panic!("command accepted after a partial replay must be last");
        };
        reply.send(Ok(())).unwrap();
        recv.try_recv().unwrap().unwrap();
        assert!(recovery.pop_front().is_none());
        assert_eq!(recovery.audio_blocks, 0);
    }
}

//! Serialize access to the native session without blocking RoomKit's runtime.

use super::TranscribeCppError as Error;
use bytes::Bytes;
use std::{path::PathBuf, sync::Arc};
use tokio::{sync::Mutex, task::spawn_blocking};
use transcribe_cpp::{Backend, CancelToken, Model, ModelOptions, RunOptions, Session};

#[derive(Debug)]
pub(super) struct Engine(Arc<Mutex<State>>);

#[derive(Debug)]
enum State {
    Pending(PathBuf, Backend),
    Loaded { session: Session, warmed: bool },
    Closed,
}

impl State {
    fn decode(
        &mut self,
        audio: Option<Bytes>,
        options: &RunOptions,
        token: &CancelToken,
    ) -> Result<String, Error> {
        // The decoder can invent speech on digital silence. A warmup (None)
        // still has to exercise the model and prepare the device.
        if audio
            .as_deref()
            .is_some_and(|pcm| pcm.iter().all(|&b| b == 0))
        {
            return Ok(String::new());
        }
        if let Self::Pending(path, backend) = self {
            *self = Self::Loaded {
                session: load(path, *backend)?,
                warmed: false,
            };
        }
        let Self::Loaded { session, warmed } = self else {
            return Err(Error::Closed);
        };
        // A silent warmup also pays the first Vulkan pipeline compilation cost.
        let samples = audio.map_or_else(|| vec![0.0; 16_000], |bytes| samples(&bytes));
        session.set_cancel_token(token);
        let result = session.run(&samples, options);
        session.clear_cancel_token();
        let result = result.map_err(|_| Error::Inference)?;
        *warmed = true;
        Ok(result.text.trim().to_owned())
    }
}

fn load(path: &std::path::Path, backend: Backend) -> Result<Session, Error> {
    if !path.is_file() {
        return Err(Error::Model);
    }
    let options = ModelOptions {
        backend,
        ..Default::default()
    };
    let model = Model::load_with(path, &options).map_err(|error| {
        if matches!(error, transcribe_cpp::Error::Backend(_)) {
            Error::Backend
        } else {
            Error::Model
        }
    })?;
    if model.arch() != "cohere_v2" {
        return Err(Error::Model);
    }
    model.session().map_err(|_| Error::Model)
}

// A detached blocking task still owns the session until the native callback
// observes cancellation. Each call installs a fresh flag, including after abort.
struct CancelOnDrop(CancelToken);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

impl Engine {
    pub(super) fn new(path: PathBuf, backend: Backend) -> Self {
        Self(Arc::new(Mutex::new(State::Pending(path, backend))))
    }

    pub(super) async fn run(
        &self,
        audio: Option<Bytes>,
        options: RunOptions,
    ) -> Result<String, Error> {
        // Cancelled waiters never reach the blocking pool.
        let mut state = Arc::clone(&self.0).lock_owned().await;
        if matches!(*state, State::Closed) {
            return Err(Error::Closed);
        }
        if audio.as_ref().is_some_and(Bytes::is_empty)
            || (audio.is_none() && matches!(*state, State::Loaded { warmed: true, .. }))
        {
            return Ok(String::new());
        }
        let guard = CancelOnDrop(CancelToken::new());
        let token = guard.0.clone();
        spawn_blocking(move || state.decode(audio, &options, &token))
            .await
            .map_err(|_| Error::Inference)?
    }

    pub(super) async fn close(&self) -> Result<(), Error> {
        let mut state = Arc::clone(&self.0).lock_owned().await;
        spawn_blocking(move || *state = State::Closed)
            .await
            .map_err(|_| Error::Inference)
    }
}

fn samples(pcm: &[u8]) -> Vec<f32> {
    pcm.as_chunks::<2>()
        .0
        .iter()
        .map(|pair| f32::from(i16::from_le_bytes(*pair)) / 32768.0)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_signed_little_endian_samples() {
        assert_eq!(samples(&[0, 128, 0, 32, 0, 0]), [-1.0, 0.25, 0.0]);
    }

    #[test]
    fn dropping_a_preview_cancels_only_its_own_native_call() {
        let preview = CancelOnDrop(CancelToken::new());
        let callback = preview.0.clone();
        let next = CancelOnDrop(CancelToken::new());
        drop(preview);
        assert!(callback.is_cancelled());
        assert!(!next.0.is_cancelled());
    }
}

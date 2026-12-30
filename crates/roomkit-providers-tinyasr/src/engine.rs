//! Load the weights once and recognize without blocking `RoomKit`'s runtime.
use super::{TinyAsrError as Error, VAD_FILE};
use bytes::Bytes;
use std::{
    fmt,
    path::{Path, PathBuf},
    sync::Arc,
};
use tinyasr::{DEFAULT_BEAM, Models, Transcription};
use tokio::{sync::Mutex, task::spawn_blocking};

pub(super) struct Engine {
    path: PathBuf,
    threads: usize,
    state: Mutex<State>,
}

/// The weights are only read: utterances share them and run at the same time.
enum State {
    Pending,
    Loaded(Arc<Models>),
    Closed,
}

impl fmt::Debug for Engine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Engine")
            .field("threads", &self.threads)
            .finish_non_exhaustive()
    }
}

impl Engine {
    pub(super) fn new(path: PathBuf, threads: usize) -> Self {
        Self {
            path,
            threads,
            state: Mutex::new(State::Pending),
        }
    }

    pub(super) async fn transcribe(&self, pcm: Bytes, language: String) -> Result<String, Error> {
        if pcm.iter().all(|&byte| byte == 0) {
            return match *self.state.lock().await {
                State::Closed => Err(Error::Closed),
                State::Pending | State::Loaded(_) => Ok(String::new()),
            };
        }
        let models = self.models().await?;
        spawn_blocking(move || recognize(&models, &samples(&pcm), &language))
            .await
            .map_err(|_| Error::Inference)?
    }

    /// Load the weights and check that they hold the language.
    pub(super) async fn warmup(&self, language: String) -> Result<(), Error> {
        let models = self.models().await?;
        check(&models, &language)
    }

    pub(super) async fn close(&self) {
        *self.state.lock().await = State::Closed;
    }

    async fn models(&self) -> Result<Arc<Models>, Error> {
        // Held while loading: utterances that arrive meanwhile wait for one load.
        let mut state = self.state.lock().await;
        match &*state {
            State::Loaded(models) => return Ok(Arc::clone(models)),
            State::Closed => return Err(Error::Closed),
            State::Pending => {}
        }
        let (path, threads) = (self.path.clone(), self.threads);
        let models = spawn_blocking(move || load(&path, threads))
            .await
            .map_err(|_| Error::Model)??;
        *state = State::Loaded(Arc::clone(&models));
        Ok(models)
    }
}

fn load(path: &Path, threads: usize) -> Result<Arc<Models>, Error> {
    let vad = path.with_file_name(VAD_FILE);
    let mut models = Models::load_file(path, vad).map_err(|_| Error::Model)?;
    models.set_threads(threads);
    Ok(Arc::new(models))
}

fn check(models: &Models, language: &str) -> Result<(), Error> {
    let known = models.langs();
    if known.contains(&language) {
        Ok(())
    } else {
        Err(Error::Language(known.join(", ")))
    }
}

fn recognize(models: &Models, samples: &[f32], language: &str) -> Result<String, Error> {
    check(models, language)?;
    let mut speech =
        Transcription::new(models, language, DEFAULT_BEAM).map_err(|_| Error::Inference)?;
    speech.push(samples);
    speech.finish();
    Ok(speech.flatten().fold(String::new(), |mut text, word| {
        if !word.join && !text.is_empty() {
            text.push(' ');
        }
        text.push_str(&word.text);
        text
    }))
}

fn samples(pcm: &[u8]) -> Vec<f32> {
    pcm.as_chunks::<2>()
        .0
        .iter()
        .map(|pair| f32::from(i16::from_le_bytes(*pair)) / 32768.0)
        .collect()
}

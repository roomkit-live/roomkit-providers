//! Local NVIDIA Nemotron 3.5 Decision inference on Apple silicon.
mod worker;

use roomkit_ai::classifiers::{
    Answers, Classifier, ClassifierError, ClassifierFuture, Questions, SharedState,
};
use roomkit_providers_client::decisions::snapshot;
use roomkit_providers_system_one::{expected_answers, request};
use std::{path::PathBuf, time::Duration};
use tokio::sync::Mutex;
use worker::Worker;

/// Model identifier used by the System One protocol.
pub const MODEL: &str = "nvidia/NVIDIA-Nemotron-3.5-Decision-8B-BF16";

/// Settings for a local MLX classifier.
#[derive(Debug, Clone, Copy)]
pub struct MlxClassifierOptions {
    /// Deadline for a batch, including queueing and any initial model load.
    pub timeout: Duration,
}

impl Default for MlxClassifierOptions {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(60),
        }
    }
}

#[derive(Default)]
struct State {
    worker: Option<Worker>,
    closed: bool,
}

/// Owns one local MLX process. Batches share the loaded weights and run in order.
pub struct MlxClassifier {
    model_dir: PathBuf,
    python: PathBuf,
    timeout: Duration,
    state: Mutex<State>,
    script: &'static str,
}

impl std::fmt::Debug for MlxClassifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MlxClassifier")
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

impl MlxClassifier {
    /// Use a local snapshot and the absolute Python executable of its MLX environment.
    /// The first batch starts the process unless [`Self::start`] has warmed it up.
    ///
    /// # Errors
    /// Returns an error for invalid paths or a non-positive or unrepresentable timeout.
    pub fn new(
        model_dir: PathBuf,
        python_executable: PathBuf,
        options: MlxClassifierOptions,
    ) -> Result<Self, ClassifierError> {
        if !python_executable.is_absolute() || !python_executable.is_file() {
            return Err(ClassifierError::new(
                "MLX needs an absolute Python executable path",
            ));
        }
        if !model_dir.is_dir() {
            return Err(ClassifierError::new("MLX needs a local model directory"));
        }
        let timeout = options.timeout;
        if timeout.is_zero() || std::time::Instant::now().checked_add(timeout).is_none() {
            return Err(ClassifierError::new("invalid MLX timeout"));
        }
        Ok(Self {
            model_dir,
            python: python_executable,
            timeout,
            state: Mutex::default(),
            script: include_str!("worker.py"),
        })
    }

    /// Load the model once and wait for the worker to be ready.
    ///
    /// # Errors
    /// Returns an error on timeout, after close or if the local runtime cannot start.
    pub async fn start(&self) -> Result<(), ClassifierError> {
        self.run(None).await.map(drop)
    }

    async fn run(&self, body: Option<Vec<u8>>) -> Result<Vec<u8>, ClassifierError> {
        tokio::time::timeout(self.timeout, async {
            let mut state = self.state.lock().await;
            if state.closed {
                return Err(ClassifierError::new("MLX classifier is closed"));
            }
            // Cancellation or a broken pipe drops the in-flight process. A later
            // batch can never consume an earlier batch's unread response.
            let mut worker = match state.worker.take() {
                Some(worker) => worker,
                None => Worker::start(&self.python, &self.model_dir, self.script).await?,
            };
            let result = if let Some(body) = body {
                worker.classify(body).await?
            } else {
                Ok(Vec::new())
            };
            state.worker = Some(worker);
            result
        })
        .await
        .map_err(|_| ClassifierError::new("MLX classifier timed out"))?
    }
}

impl Classifier for MlxClassifier {
    fn classify<'a>(
        &'a self,
        state: &'a SharedState,
        questions: &'a Questions,
    ) -> ClassifierFuture<'a, Answers> {
        Box::pin(async move {
            let asked = snapshot(questions);
            let body = request("MLX", MODEL, &state.snapshot(), &asked)?;
            let response = self.run(Some(body)).await?;
            Ok(expected_answers("MLX", &response, &asked)?)
        })
    }

    fn close(&self) -> ClassifierFuture<'_, ()> {
        Box::pin(async move {
            let mut state = self.state.lock().await;
            state.closed = true;
            if let Some(worker) = state.worker.take() {
                worker.stop().await?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests;

//! A local duplex.cpp session. The isolated driver loads `DuplexKit`'s KV brain
//! without importing the host audio runtime. Each engine owns exactly one cache.
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::Mutex,
    time::timeout,
};

const LIMIT: usize = 1 << 20;

/// Trusted local assets. Never accept these paths from a caller on the voice channel.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Interpreter with the driver dependencies installed.
    pub python: PathBuf,
    /// Local GGUF file.
    pub model: PathBuf,
    /// Local duplex.cpp shared library.
    pub library: PathBuf,
    /// `DuplexKit` checkout containing the Python modules.
    pub kit: PathBuf,
    /// Number of tokens available to the model.
    pub context_size: u32,
    /// Maximum generated response length.
    pub max_tokens: u32,
    /// Sampling temperature, zero for greedy decoding.
    pub temperature: f32,
    /// Replace the built-in French turn instructions.
    pub template: Option<String>,
}

/// Errors deliberately omit paths, prompts, model output and driver diagnostics.
#[derive(Debug, thiserror::Error, PartialEq)]
pub enum Error {
    /// Invalid paths or model limits.
    #[error("invalid duplex.cpp configuration or missing local assets")]
    Config,
    /// A command is inconsistent with the session.
    #[error("invalid duplex.cpp operation, session state or playback prefix")]
    State,
    /// The isolated process failed or returned malformed output.
    #[error("duplex.cpp driver failed or returned an invalid response")]
    Driver,
    /// The process exceeded its request deadline.
    #[error("duplex.cpp request timed out")]
    Timeout,
}

/// A cumulative transcript, interruption probe, or cache operation.
#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// Start a fresh session with a persona.
    Reset {
        /// Persona, cumulative transcript, or confirmed response prefix.
        text: String,
    },
    /// Replace a provisional user transcript.
    Preview {
        /// Persona, cumulative transcript, or confirmed response prefix.
        text: String,
    },
    /// Commit the final user transcript and generate a response.
    Answer {
        /// Persona, cumulative transcript, or confirmed response prefix.
        text: String,
    },
    /// Probe the independent overlap sequence.
    Overlap {
        /// Persona, cumulative transcript, or confirmed response prefix.
        text: String,
        /// Portion of the current answer preceding the overlap.
        heard: String,
        /// Exact remaining source text.
        rest: String,
    },
    /// Release the overlap sequence.
    EndOverlap,
    /// Replace the last response with the confirmed source prefix.
    Sync {
        /// Persona, cumulative transcript, or confirmed response prefix.
        text: String,
    },
    /// Discard the provisional transcript.
    Cancel,
}

struct Worker {
    process: Child,
    tx: ChildStdin,
    rx: BufReader<ChildStdout>,
    answer: Option<String>,
}

impl Worker {
    async fn start(cfg: &Config) -> Result<Self, Error> {
        let mut process = Command::new(&cfg.python)
            .args(["-I", "-u", "-c", include_str!("worker.py")])
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| Error::Driver)?;
        let mut worker = Self {
            tx: process.stdin.take().ok_or(Error::Driver)?,
            rx: BufReader::new(process.stdout.take().ok_or(Error::Driver)?),
            process,
            answer: None,
        };
        if worker.exchange(cfg).await? != "ready" {
            return Err(Error::Driver);
        }
        Ok(worker)
    }

    async fn exchange(&mut self, value: &impl Serialize) -> Result<String, Error> {
        let mut data = serde_json::to_vec(value).map_err(|_| Error::State)?;
        if data.len() >= LIMIT {
            return Err(Error::State);
        }
        data.push(b'\n');
        self.tx.write_all(&data).await.map_err(|_| Error::Driver)?;
        data.clear();
        (&mut self.rx)
            .take(LIMIT as u64)
            .read_until(b'\n', &mut data)
            .await
            .map_err(|_| Error::Driver)?;
        if data.last() != Some(&b'\n') {
            return Err(Error::Driver);
        }
        serde_json::from_slice(&data).map_err(|_| Error::Driver)
    }
}

fn validate(request: &Request, answer: Option<&str>) -> Result<(), Error> {
    let valid = match request {
        Request::Sync { text } => answer.is_some_and(|s| s.starts_with(text)),
        Request::Overlap { heard, rest, .. } => {
            answer.is_some_and(|s| s.strip_prefix(heard) == Some(rest))
        }
        Request::Reset { .. }
        | Request::Preview { .. }
        | Request::Answer { .. }
        | Request::EndOverlap
        | Request::Cancel => true,
    };
    if valid { Ok(()) } else { Err(Error::State) }
}

/// Serialized native session. Reset is required before the first turn and after
/// a cancelled or failed exchange. A late driver reply can never cross sessions.
pub struct DuplexCppEngine {
    config: Config,
    worker: Mutex<Option<Worker>>,
}

impl DuplexCppEngine {
    /// Validate local resources without loading the model.
    ///
    /// # Errors
    /// Returns [`Error::Config`] for missing files or invalid inference limits.
    pub fn new(mut config: Config) -> Result<Self, Error> {
        if [&config.python, &config.model, &config.library]
            .iter()
            .any(|p| !p.is_absolute() || !p.is_file())
            || !config.kit.is_absolute()
            || !config
                .kit
                .join("duplex_kit/llm/streaming_kv_brain.py")
                .is_file()
            || !(256..=131_072).contains(&config.context_size)
            || config.max_tokens == 0
            || config.max_tokens >= config.context_size
            || !(0.0..=2.0).contains(&config.temperature)
        {
            return Err(Error::Config);
        }
        config
            .template
            .get_or_insert_with(|| include_str!("instructions_fr.txt").into());
        Ok(Self {
            config,
            worker: Mutex::new(None),
        })
    }

    /// Send a command. Only an answer or an overlap vote returns nonempty text.
    ///
    /// # Errors
    /// Rejects invalid playback prefixes and requests before reset. A driver
    /// failure or timeout discards the model state and requires a new reset.
    pub async fn request(&self, request: Request) -> Result<String, Error> {
        let mut guard = self.worker.lock().await;
        validate(&request, guard.as_ref().and_then(|w| w.answer.as_deref()))?;
        // Move the child out while awaiting I/O. Cancellation drops and kills it.
        let mut worker = match guard.take() {
            Some(worker) => worker,
            None if matches!(request, Request::Reset { .. }) => {
                timeout(Duration::from_secs(60), Worker::start(&self.config))
                    .await
                    .map_err(|_| Error::Timeout)??
            }
            None => return Err(Error::State),
        };
        let result = timeout(Duration::from_secs(30), worker.exchange(&request))
            .await
            .map_err(|_| Error::Timeout)??;
        match request {
            Request::Reset { .. } | Request::Sync { .. } => worker.answer = None,
            Request::Answer { .. } => worker.answer = Some(result.clone()),
            Request::Preview { .. }
            | Request::Overlap { .. }
            | Request::EndOverlap
            | Request::Cancel => {}
        }
        *guard = Some(worker);
        Ok(result)
    }

    /// Shut down the driver, killing an unresponsive child after three seconds.
    pub async fn close(&self) {
        let mut guard = self.worker.lock().await;
        if let Some(mut worker) = guard.take() {
            drop(worker.tx);
            if timeout(Duration::from_secs(3), worker.process.wait())
                .await
                .is_err()
            {
                drop(worker.process.kill().await);
            }
        }
    }
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Request").finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config").finish_non_exhaustive()
    }
}

impl std::fmt::Debug for DuplexCppEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DuplexCppEngine").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_prefix_and_split_must_match_the_current_answer() {
        let answer = Some("Arrêt à onze.");
        let sync = Request::Sync {
            text: "Arrêt à".into(),
        };
        assert!(validate(&sync, answer).is_ok());
        assert_eq!(validate(&sync, None), Err(Error::State));
        assert_eq!(validate(&sync, Some("Un, deux")), Err(Error::State));
        let split = Request::Overlap {
            text: "Stop".into(),
            heard: "Arrêt".into(),
            rest: " à onze.".into(),
        };
        assert!(validate(&split, answer).is_ok());
        assert_eq!(validate(&split, Some("Arrêt à dix.")), Err(Error::State));
        assert!(!format!("{split:?}").contains("onze"));
    }

    #[test]
    fn reject_unknown_operations() {
        assert!(serde_json::from_str::<Request>(r#"{"op":"other"}"#).is_err());
    }
}

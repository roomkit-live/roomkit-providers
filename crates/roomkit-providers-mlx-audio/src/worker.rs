use super::{Config, MlxAudioError};
use roomkit::{model::Metadata, voice::TranscriptionResult};
use serde::Deserialize;
use std::process::Stdio;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStdin, ChildStdout, Command},
};

#[derive(Debug)]
pub(super) struct Worker {
    child: Child,
    input: ChildStdin,
    output: ChildStdout,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Reply {
    Ready {
        ready: bool,
    },
    Text {
        text: String,
        #[serde(default)]
        words: Vec<Metadata>,
    },
    Error {
        error: String,
    },
}

const PIPE: MlxAudioError = MlxAudioError::Worker("connection lost");
const PROTOCOL: MlxAudioError = MlxAudioError::Worker("invalid response");

impl Worker {
    pub(super) async fn start(config: &Config) -> Result<Self, MlxAudioError> {
        let mut child = Command::new(&config.python)
            .env_remove("OPENAI_API_KEY")
            .env_remove("TYPESAFE_API_KEY")
            .args(["-I", "-u", "-c", include_str!("worker.py")])
            .arg(&config.model)
            .arg(&config.options.transcript_mode)
            .arg(config.options.max_tokens.to_string())
            .arg(config.options.word_timestamps.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| MlxAudioError::Worker("cannot start Python executable"))?;
        let mut worker = Self {
            input: child.stdin.take().ok_or(PIPE)?,
            output: child.stdout.take().ok_or(PIPE)?,
            child,
        };
        match worker.reply().await? {
            Reply::Ready { ready: true } => Ok(worker),
            Reply::Ready { ready: false } | Reply::Text { .. } | Reply::Error { .. } => {
                Err(PROTOCOL)
            }
        }
    }

    async fn reply(&mut self) -> Result<Reply, MlxAudioError> {
        let size = self.output.read_u32_le().await.map_err(|_| PIPE)?;
        if !(1..=1024 * 1024).contains(&size) {
            return Err(PROTOCOL);
        }
        let mut payload = vec![0; size as usize];
        self.output
            .read_exact(&mut payload)
            .await
            .map_err(|_| PIPE)?;
        match serde_json::from_slice(&payload).map_err(|_| PROTOCOL)? {
            Reply::Error { error } => Err(MlxAudioError::Worker(match error.as_str() {
                "runtime" => "install mlx-audio in the selected interpreter",
                "architecture" => "expected a Cohere Transcribe 2 or Nano MLX model",
                "model" => "cannot load the local model",
                "inference" => "transcription failed",
                _ => "unknown error",
            })),
            other @ (Reply::Ready { .. } | Reply::Text { .. }) => Ok(other),
        }
    }

    pub(super) async fn decode(
        &mut self,
        pcm: &[u8],
        language: &str,
    ) -> Result<TranscriptionResult, MlxAudioError> {
        let header = serde_json::json!({"language": language, "bytes": pcm.len()});
        self.input
            .write_all(format!("{header}\n").as_bytes())
            .await
            .map_err(|_| PIPE)?;
        self.input.write_all(pcm).await.map_err(|_| PIPE)?;
        match self.reply().await? {
            Reply::Text { text, words } => {
                let mut result = TranscriptionResult::new(text);
                result.words = words;
                Ok(result)
            }
            Reply::Ready { .. } | Reply::Error { .. } => Err(PROTOCOL),
        }
    }

    pub(super) async fn stop(mut self) -> Result<(), MlxAudioError> {
        self.child
            .kill()
            .await
            .map_err(|_| MlxAudioError::Worker("could not stop Python"))
    }
}

//! A private pipe to the embedded Python worker. Never surface diagnostics
//! from third-party code, which may include application input.
use roomkit_ai::classifiers::ClassifierError;
use serde_json::Value;
use std::{io, path::Path, process::Stdio};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStdin, ChildStdout, Command},
};

const MAX_REPLY: u32 = 16 * 1024 * 1024;

pub(super) struct Worker {
    child: Child,
    input: ChildStdin,
    output: ChildStdout,
}

fn disconnected(_: io::Error) -> ClassifierError {
    ClassifierError::new("MLX worker disconnected")
}

fn invalid() -> ClassifierError {
    ClassifierError::new("invalid MLX worker response")
}

impl Worker {
    pub(super) async fn start(
        python: &Path,
        model: &Path,
        script: &str,
    ) -> Result<Self, ClassifierError> {
        let mut child = Command::new(python)
            .args(["-I", "-u", "-c", script])
            .arg(model)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| ClassifierError::new("cannot start MLX Python process"))?;
        let mut worker = Self {
            input: child.stdin.take().ok_or_else(invalid)?,
            output: child.stdout.take().ok_or_else(invalid)?,
            child,
        };
        let (_, reply) = worker.read().await?;
        if reply.get("ready").and_then(Value::as_bool) != Some(true) {
            return Err(ClassifierError::new(
                match reply.get("error").and_then(Value::as_str) {
                    Some("runtime") => {
                        "install mlx, mlx-lm and transformers in the selected Python environment"
                    }
                    Some("metal") => "MLX requires Metal on Apple silicon",
                    Some("architecture") => "MLX needs a Nemotron 3.5 Decision checkpoint",
                    _ => "cannot load the local MLX decision model and tokenizer",
                },
            ));
        }
        Ok(worker)
    }

    async fn read(&mut self) -> Result<(Vec<u8>, Value), ClassifierError> {
        let size = self.output.read_u32_le().await.map_err(disconnected)?;
        if size == 0 || size > MAX_REPLY {
            return Err(invalid());
        }
        let mut data = vec![0; size as usize];
        self.output
            .read_exact(&mut data)
            .await
            .map_err(disconnected)?;
        let value = serde_json::from_slice(&data).map_err(|_| invalid())?;
        Ok((data, value))
    }

    // Rejected inputs leave the worker ready for another batch. A failed
    // inference or protocol error invalidates the process.
    pub(super) async fn classify(
        &mut self,
        mut body: Vec<u8>,
    ) -> Result<Result<Vec<u8>, ClassifierError>, ClassifierError> {
        body.push(b'\n');
        self.input.write_all(&body).await.map_err(disconnected)?;
        let (data, value) = self.read().await?;
        match value.get("error").and_then(Value::as_str) {
            None if value.get("answers").is_some_and(Value::is_object) => Ok(Ok(data)),
            Some("context") => Ok(Err(ClassifierError::new(
                "MLX decision exceeds the model context",
            ))),
            Some("input") => Ok(Err(ClassifierError::new("invalid MLX decision input"))),
            Some("inference") => Err(ClassifierError::new("MLX decision inference failed")),
            _ => Err(invalid()),
        }
    }

    pub(super) async fn stop(mut self) -> Result<(), ClassifierError> {
        self.child.kill().await.map_err(disconnected)
    }
}

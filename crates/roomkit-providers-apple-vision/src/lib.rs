//! Apple Vision text recognition for RoomKit. All images stay on this Mac.
use roomkit::{
    ChannelError,
    model::Metadata,
    video::{VideoFrame, VideoFrameOptions, VideoFuture, VisionProvider, VisionResult},
};
use serde::Deserialize;
use serde_json::json;
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::Mutex,
};

#[derive(Deserialize)]
struct Candidate {
    text: String,
    confidence: f64,
    bounds: [f64; 4],
}

fn recognized(candidates: Vec<Candidate>, frame: &VideoFrame) -> VisionResult {
    let (w, h) = (f64::from(frame.width), f64::from(frame.height));
    let mut lines = Vec::new();
    let mut blocks = Vec::new();
    for candidate in candidates.into_iter().take(160) {
        let Candidate {
            text,
            confidence,
            bounds: [left, bottom, right, top],
        } = candidate;
        if !(0.5..=1.).contains(&confidence) || text.trim().is_empty() || text.len() > 160 {
            continue;
        }
        let x = (left * w).floor().clamp(0., w);
        let y = ((1. - top) * h).floor().clamp(0., h);
        let width = (right * w).ceil().min(w) - x;
        let height = ((1. - bottom) * h).ceil().min(h) - y;
        if width <= 0. || height <= 0. {
            continue;
        }
        // All four values are integer pixels bounded by the input dimensions.
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped image bounds are integral pixels in 0..=8192"
        )]
        let rect = [x, y, width, height].map(|v| v as u32);
        blocks.push(json!({"text":text,"confidence":confidence,"rect":rect}));
        lines.push(text);
    }
    let mut result = VisionResult::new(lines.join("\n"));
    result.text = Some(result.description.clone());
    result
        .metadata
        .insert("sequence".into(), json!(frame.sequence));
    result.metadata.insert("blocks".into(), blocks.into());
    result
}

#[derive(Debug)]
struct Worker {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}
impl Worker {
    fn start() -> Result<Self, ChannelError> {
        if !cfg!(target_os = "macos") {
            return Err("Apple Vision requires macOS".into());
        }
        let mut command = Command::new("/usr/bin/xcrun");
        #[cfg(unix)]
        command.process_group(0);
        let mut child = command
            .args(["swift", "-e", include_str!("apple.swift")])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let input = child.stdin.take().ok_or("OCR stdin unavailable")?;
        let output = BufReader::new(child.stdout.take().ok_or("OCR stdout unavailable")?);
        Ok(Self {
            child,
            input,
            output,
        })
    }
    async fn exchange(&mut self, frame: &VideoFrame) -> Result<Vec<Candidate>, ChannelError> {
        self.input.write_u32(frame.width).await?;
        self.input.write_u32(frame.height).await?;
        self.input.write_all(&frame.data).await?;
        self.input.flush().await?;
        let mut line = String::new();
        self.output.read_line(&mut line).await?;
        Ok(serde_json::from_str(&line)?)
    }
}

/// An on-device text detector. The worker starts on demand, once per session.
#[derive(Default, Debug)]
pub struct AppleVisionOcr(Mutex<Option<Worker>>);

impl AppleVisionOcr {
    /// Create a provider without starting the platform helper.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
    async fn read(&self, frame: &VideoFrame) -> Result<VisionResult, ChannelError> {
        if frame.codec != "raw_rgb24"
            || !(1..=8192).contains(&frame.width)
            || !(1..=8192).contains(&frame.height)
            || frame.data.len() != (frame.width * frame.height * 3) as usize
        {
            return Err("Expected packed RGB24 up to 8192 by 8192 pixels".into());
        }
        let mut slot = self.0.lock().await;
        // Removing the worker until success ensures cancellation or a broken
        // pipe cannot deliver a late OCR answer to the next caller.
        let mut worker = match slot.take() {
            Some(w) => w,
            None => Worker::start()?,
        };
        let words = tokio::time::timeout(Duration::from_secs(12), worker.exchange(frame)).await??;
        *slot = Some(worker);
        Ok(recognized(words, frame))
    }
}

impl VisionProvider for AppleVisionOcr {
    fn analyze_frame<'a>(
        &'a self,
        frame: &'a VideoFrame,
        _prompt: Option<&'a str>,
        response_schema: Option<&'a Metadata>,
    ) -> VideoFuture<'a, VisionResult> {
        Box::pin(async move {
            if response_schema.is_some() {
                return Err("Apple Vision does not support a response schema".into());
            }
            self.read(frame).await
        })
    }
    fn warmup(&self) -> VideoFuture<'_> {
        Box::pin(async move {
            let frame = VideoFrame::new(
                vec![0; 96 * 96 * 3].into(),
                VideoFrameOptions {
                    width: 96,
                    height: 96,
                    codec: "raw_rgb24".into(),
                    ..Default::default()
                },
            )?;
            self.read(&frame).await?;
            Ok(())
        })
    }
    fn close(&self) -> VideoFuture<'_> {
        Box::pin(async move {
            if let Some(mut worker) = self.0.lock().await.take() {
                drop(worker.input);
                if tokio::time::timeout(Duration::from_secs(1), worker.child.wait())
                    .await
                    .is_err()
                {
                    worker.child.kill().await?;
                }
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn labels_are_filtered_and_projected_to_the_correct_frame() -> Result<(), ChannelError> {
        let frame = VideoFrame::new(
            vec![0; 30000].into(),
            VideoFrameOptions {
                width: 100,
                height: 100,
                codec: "raw_rgb24".into(),
                sequence: 42,
                ..Default::default()
            },
        )?;
        let result = recognized(
            vec![
                Candidate {
                    text: "RBC".into(),
                    confidence: 0.9,
                    bounds: [0.25, 0.5, 0.75, 0.75],
                },
                Candidate {
                    text: "noise".into(),
                    confidence: 0.2,
                    bounds: [0., 0., 1., 1.],
                },
            ],
            &frame,
        );
        assert_eq!(result.description, "RBC");
        assert_eq!(result.metadata["sequence"], 42);
        assert_eq!(
            result.metadata["blocks"][0]["rect"],
            json!([25, 25, 50, 25])
        );
        Ok(())
    }
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn native_warmup_and_shutdown() -> Result<(), ChannelError> {
        let ocr = AppleVisionOcr::new();
        ocr.warmup().await?;
        ocr.close().await?;
        Ok(())
    }
}

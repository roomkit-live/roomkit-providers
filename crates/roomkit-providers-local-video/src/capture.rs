//! One owner thread per open device. Native cameras need not implement Send.
use std::{
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

use roomkit::{
    ChannelError,
    video::{
        VideoDisconnectCallback, VideoFrame, VideoFrameOptions, VideoReceivedCallback,
        VideoSession, VideoSessionReadyCallback, VideoSessionState,
    },
};
use tokio::sync::oneshot;

use crate::{
    LocalVideoOptions,
    device::{Open, ReadFrame, Rgb},
};

#[derive(Clone, Default)]
pub(crate) struct Callbacks {
    pub(crate) ready: Vec<VideoSessionReadyCallback>,
    pub(crate) frames: Vec<VideoReceivedCallback>,
    pub(crate) disconnected: Vec<VideoDisconnectCallback>,
}

pub(crate) struct Capture {
    // Sending once starts delivery. Dropping the sender stops it, including on
    // cancellation of start_capture while the native open is still pending.
    run: Option<mpsc::Sender<()>>,
    finished: Option<oneshot::Receiver<()>>,
}

impl Capture {
    pub(crate) async fn start(
        options: LocalVideoOptions,
        open: Open,
        session: Arc<VideoSession>,
        mut callbacks: Callbacks,
    ) -> Result<Self, ChannelError> {
        let (opened, result) = oneshot::channel();
        let (run, commands) = mpsc::channel();
        let (done, finished) = oneshot::channel();
        let ready = std::mem::take(&mut callbacks.ready);
        let source = Arc::clone(&session);
        let runtime = tokio::runtime::Handle::try_current().ok();
        thread::Builder::new()
            .name("roomkit-camera".into())
            .spawn(move || {
                let mut read = match open(options) {
                    Ok(read) => read,
                    Err(error) => {
                        drop(opened.send(Err(error)));
                        return;
                    }
                };
                if opened.send(Ok(())).is_err() || commands.recv().is_err() {
                    return;
                }
                let _runtime = runtime.as_ref().map(tokio::runtime::Handle::enter);
                capture_loop(&mut read, &source, &callbacks, &commands, options.fps);
                drop(read);
                let _ = done.send(());
            })?;
        result
            .await
            .map_err(|_| "camera worker stopped during open")??;
        for callback in ready {
            callback(Arc::clone(&session));
        }
        run.send(())?;
        Ok(Self {
            run: Some(run),
            finished: Some(finished),
        })
    }

    pub(crate) fn running(&self) -> bool {
        self.run.is_some()
    }

    pub(crate) fn cancel(&mut self) {
        self.run = None;
    }

    pub(crate) async fn stop(&mut self) -> Result<(), ChannelError> {
        self.cancel();
        let Some(finished) = &mut self.finished else {
            return Ok(());
        };
        let result = tokio::time::timeout(Duration::from_secs(3), finished)
            .await
            .map_err(|_| "camera worker did not stop within three seconds")?;
        self.finished = None;
        result.map_err(|_| "camera worker exited unexpectedly".into())
    }
}

fn capture_loop(
    read: &mut ReadFrame,
    session: &Arc<VideoSession>,
    callbacks: &Callbacks,
    commands: &mpsc::Receiver<()>,
    fps: u32,
) {
    let interval = Duration::from_secs_f64(1.0 / f64::from(fps));
    let start = Instant::now();
    for sequence in 0.. {
        let before = Instant::now();
        let result = read().and_then(|rgb| frame(rgb, start, sequence));
        // A stop may have arrived during a blocking read.
        if commands.try_recv() != Err(mpsc::TryRecvError::Empty) {
            return;
        }
        match result {
            Ok(frame) => {
                for callback in &callbacks.frames {
                    callback(Arc::clone(session), frame.clone());
                }
            }
            Err(error) => {
                tracing::warn!(%error, "local camera stopped delivering frames");
                session.state.send_replace(VideoSessionState::Ended);
                for callback in &callbacks.disconnected {
                    callback(Arc::clone(session));
                }
                return;
            }
        }
        if commands.recv_timeout(interval.saturating_sub(before.elapsed()))
            != Err(mpsc::RecvTimeoutError::Timeout)
        {
            return;
        }
    }
}

fn frame(rgb: Rgb, start: Instant, sequence: u64) -> Result<VideoFrame, ChannelError> {
    let expected = (rgb.width as usize)
        .checked_mul(rgb.height as usize)
        .and_then(|pixels| pixels.checked_mul(3));
    if expected != Some(rgb.data.len()) {
        return Err("camera frame does not match its RGB dimensions".into());
    }
    Ok(VideoFrame::new(
        rgb.data.into(),
        VideoFrameOptions {
            codec: "raw_rgb24".into(),
            width: rgb.width,
            height: rgb.height,
            timestamp_ms: Some(start.elapsed().as_secs_f64() * 1000.0),
            sequence,
            keyframe: sequence == 0,
            ..Default::default()
        },
    )?)
}

//! One owner thread per open device. Native cameras need not implement Send.
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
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
use tokio::sync::{oneshot, watch};

use crate::{
    LocalVideoOptions,
    backend::lock,
    device::{Open, ReadFrame, Rgb},
};

#[derive(Clone, Default)]
pub(crate) struct Callbacks {
    pub(crate) ready: Vec<VideoSessionReadyCallback>,
    pub(crate) frames: Vec<VideoReceivedCallback>,
    pub(crate) disconnected: Vec<VideoDisconnectCallback>,
}

struct Clock {
    started: Instant,
    next: AtomicU64,
}

pub(crate) struct Capture {
    clock: Arc<Clock>,
    pub(crate) session: Arc<VideoSession>,
    // Only competing starts wait for each other. Stop must be able to cancel
    // a pending permission prompt without waiting for the device to open.
    starting: tokio::sync::Mutex<()>,
    worker: Mutex<Option<Worker>>,
}

impl Capture {
    pub(crate) fn new(session: Arc<VideoSession>) -> Self {
        Self {
            session,
            clock: Arc::new(Clock {
                started: Instant::now(),
                next: AtomicU64::new(0),
            }),
            starting: tokio::sync::Mutex::default(),
            worker: Mutex::default(),
        }
    }

    pub(crate) async fn start(
        &self,
        options: LocalVideoOptions,
        open: Open,
        mut callbacks: Callbacks,
    ) -> Result<(), ChannelError> {
        let _start = self.starting.lock().await;
        self.check_active()?;
        let previous = {
            let slot = lock(&self.worker);
            if slot.as_ref().is_some_and(Worker::running) {
                return Ok(());
            }
            slot.as_ref().map(|w| w.finished.clone())
        };
        // A cancelled stop may still be releasing the native device.
        self.wait(previous).await?;
        let ready = std::mem::take(&mut callbacks.ready);
        let opening = {
            let mut slot = lock(&self.worker);
            self.check_active()?;
            let (worker, opening) = Worker::spawn(
                options,
                open,
                Arc::clone(&self.session),
                callbacks,
                Arc::clone(&self.clock),
            )?;
            *slot = Some(worker);
            opening
        };
        let run = opening.wait().await?;
        for callback in ready {
            self.check_opening()?;
            callback(Arc::clone(&self.session));
        }
        let mut slot = lock(&self.worker);
        let worker = slot.as_mut().ok_or("camera opening cancelled")?;
        worker.opening.take().ok_or("camera opening cancelled")?;
        self.check_active()?;
        run.send(())?;
        worker.run = Some(run);
        Ok(())
    }

    fn check_active(&self) -> Result<(), ChannelError> {
        if *self.session.state.borrow() == VideoSessionState::Ended {
            return Err("camera session is unavailable".into());
        }
        Ok(())
    }

    fn check_opening(&self) -> Result<(), ChannelError> {
        if lock(&self.worker)
            .as_ref()
            .is_none_or(|w| w.opening.is_none())
        {
            return Err("camera opening cancelled".into());
        }
        self.check_active()
    }

    // Invalidate the session and take a snapshot of this worker before the
    // first await. A concurrent restart must not become part of this stop.
    pub(crate) fn stop(&self, end: bool) -> impl Future<Output = Result<(), ChannelError>> + '_ {
        let mut slot = lock(&self.worker);
        if end {
            self.session.state.send_replace(VideoSessionState::Ended);
        }
        let finished = slot.as_mut().map(|worker| {
            worker.opening = None;
            worker.run = None;
            worker.finished.clone()
        });
        self.wait(finished)
    }

    async fn wait(&self, finished: Option<watch::Receiver<bool>>) -> Result<(), ChannelError> {
        let Some(mut finished) = finished else {
            return Ok(());
        };
        let result = tokio::time::timeout(Duration::from_secs(3), finished.wait_for(|done| *done))
            .await
            .map_err(|_| "camera worker did not stop within three seconds")?
            .map(|_| ());
        let mut slot = lock(&self.worker);
        if slot
            .as_ref()
            .is_some_and(|w| w.finished.same_channel(&finished))
        {
            *slot = None;
        }
        result.map_err(|_| "camera worker exited unexpectedly".into())
    }
}

struct Worker {
    opening: Option<Arc<oneshot::Sender<()>>>,
    run: Option<mpsc::Sender<()>>,
    finished: watch::Receiver<bool>,
}

// Until the caller has seen a successful open, dropping its future also
// drops the only sender that can enable frame delivery.
struct Opening {
    opened: oneshot::Receiver<Result<(), ChannelError>>,
    cancelled: oneshot::Receiver<()>,
    run: mpsc::Sender<()>,
}

impl Opening {
    async fn wait(self) -> Result<mpsc::Sender<()>, ChannelError> {
        tokio::select! {
            _ = self.cancelled => Err("camera opening cancelled".into()),
            result = self.opened => {
                result.map_err(|_| "camera worker stopped during open")??;
                Ok(self.run)
            }
        }
    }
}

impl Worker {
    fn running(&self) -> bool {
        self.run.is_some() && self.finished.has_changed().is_ok() && !*self.finished.borrow()
    }

    fn spawn(
        options: LocalVideoOptions,
        open: Open,
        session: Arc<VideoSession>,
        callbacks: Callbacks,
        clock: Arc<Clock>,
    ) -> Result<(Self, Opening), ChannelError> {
        let (opened, result) = oneshot::channel();
        let (run, commands) = mpsc::channel();
        let (cancel, cancelled) = oneshot::channel();
        let cancel = Arc::new(cancel);
        let pending = Arc::downgrade(&cancel);
        let (done, finished) = watch::channel(false);
        let runtime = tokio::runtime::Handle::try_current().ok();
        thread::Builder::new()
            .name("roomkit-camera".into())
            .spawn(move || {
                // Either the session or the caller can abandon an open.
                let cancelled = || pending.strong_count() == 0 || opened.is_closed();
                match open(options, &cancelled) {
                    Ok(mut read) => {
                        if opened.send(Ok(())).is_ok() && commands.recv().is_ok() {
                            let _runtime = runtime.as_ref().map(tokio::runtime::Handle::enter);
                            capture_loop(
                                &mut read,
                                &session,
                                &callbacks,
                                &commands,
                                options.fps,
                                &clock,
                            );
                        }
                    }
                    Err(error) => drop(opened.send(Err(error))),
                }
                done.send_replace(true);
            })?;
        Ok((
            Self {
                opening: Some(cancel),
                run: None,
                finished,
            },
            Opening {
                opened: result,
                cancelled,
                run,
            },
        ))
    }
}

fn capture_loop(
    read: &mut ReadFrame,
    session: &Arc<VideoSession>,
    callbacks: &Callbacks,
    commands: &mpsc::Receiver<()>,
    fps: u32,
    clock: &Clock,
) {
    let interval = Duration::from_secs_f64(1.0 / f64::from(fps));
    let mut first = true;
    loop {
        if commands.try_recv() != Err(mpsc::TryRecvError::Empty) {
            return;
        }
        let before = Instant::now();
        let result = read();
        // A stop may have arrived during a blocking read.
        if commands.try_recv() != Err(mpsc::TryRecvError::Empty) {
            return;
        }
        match result.and_then(|rgb| frame(rgb, clock, first)) {
            Ok(frame) => {
                first = false;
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

fn frame(rgb: Rgb, clock: &Clock, first: bool) -> Result<VideoFrame, ChannelError> {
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
            timestamp_ms: Some(clock.started.elapsed().as_secs_f64() * 1000.0),
            sequence: clock.next.fetch_add(1, Ordering::Relaxed),
            keyframe: first,
            ..Default::default()
        },
    )?)
}

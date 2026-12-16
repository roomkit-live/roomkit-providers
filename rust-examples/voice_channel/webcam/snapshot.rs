//! Open only for a snapshot. Keep the release path alive if the caller interrupts.
use roomkit::{
    ChannelError, VideoChannel,
    video::{VideoFrame, VideoSession, VideoSessionState},
};
use roomkit_providers_local_video::LocalVideoBackend;
use std::{sync::Arc, time::Duration};
use tokio::sync::{Mutex, broadcast, oneshot};

pub(super) struct Snapshot {
    backend: Arc<LocalVideoBackend>,
    session: Arc<VideoSession>,
    frames: broadcast::Sender<VideoFrame>,
    active: Mutex<()>,
}

impl Snapshot {
    pub(super) fn new(
        channel: &VideoChannel,
        backend: Arc<LocalVideoBackend>,
        session: Arc<VideoSession>,
    ) -> Arc<Self> {
        let frames = broadcast::Sender::new(1);
        let sender = frames.clone();
        let source = Arc::downgrade(&session);
        channel.add_media_tap(Arc::new(move |current, frame| {
            if source.ptr_eq(&Arc::downgrade(&current)) {
                drop(sender.send(frame));
            }
        }));
        Arc::new(Self {
            backend,
            session,
            frames,
            active: Mutex::new(()),
        })
    }

    pub(super) async fn take(self: &Arc<Self>) -> Result<VideoFrame, ChannelError> {
        let camera = Arc::clone(self);
        let (tx, rx) = oneshot::channel();
        // A cancelled tool drops rx. The worker still stops the camera, even
        // if the cancellation happens after start_capture returned.
        tokio::spawn(async move {
            let Ok(_active) = camera.active.try_lock() else {
                drop(tx.send(Err("a snapshot is in progress".into())));
                return;
            };
            if let Err(err) = capture_and_stop(
                tx,
                camera.capture(),
                camera.backend.stop_capture(&camera.session),
            )
            .await
            {
                println!("Webcam | capture or release failed after cancellation: {err}");
            }
        });
        rx.await?
    }

    async fn capture(&self) -> Result<VideoFrame, ChannelError> {
        let mut frames = self.frames.subscribe();
        let mut state = self.session.state.subscribe();
        self.backend.start_capture(&self.session).await?;
        tokio::select! {
            biased;
            _ = state.wait_for(|s| *s == VideoSessionState::Ended) => Err("camera disconnected".into()),
            frame = exposed_frame(&mut frames) => frame,
        }
    }
}

async fn capture_and_stop(
    mut reply: oneshot::Sender<Result<VideoFrame, ChannelError>>,
    capture: impl Future<Output = Result<VideoFrame, ChannelError>>,
    stop: impl Future<Output = Result<(), ChannelError>>,
) -> Result<(), ChannelError> {
    let shot = tokio::select! {
        biased;
        () = reply.closed() => return stop.await,
        result = tokio::time::timeout(Duration::from_secs(8), capture) =>
            result.unwrap_or_else(|_| Err("webcam capture timed out".into())),
    };
    // The receiver may have closed while the driver was stopping.
    if let Err(Err(err)) = reply.send(stop.await.and(shot)) {
        return Err(err);
    }
    Ok(())
}

// Match the Python webcam tool's five warmup frames for auto-exposure.
async fn exposed_frame(
    frames: &mut broadcast::Receiver<VideoFrame>,
) -> Result<VideoFrame, ChannelError> {
    let mut warmup = 5;
    loop {
        match frames.recv().await {
            Ok(frame) if warmup == 0 => return Ok(frame),
            Ok(_) => warmup -= 1,
            Err(broadcast::error::RecvError::Lagged(_)) => {}
            Err(broadcast::error::RecvError::Closed) => return Err("camera channel closed".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use roomkit::video::VideoFrameOptions;

    #[tokio::test]
    async fn every_request_waits_for_fresh_frames_after_exposure() -> Result<(), ChannelError> {
        let frames = broadcast::Sender::new(8);
        for start in [0, 6] {
            let mut input = frames.subscribe();
            for sequence in start..start + 6 {
                frames.send(VideoFrame::new(
                    vec![0; 3].into(),
                    VideoFrameOptions {
                        width: 1,
                        height: 1,
                        codec: "raw_rgb24".into(),
                        sequence,
                        ..Default::default()
                    },
                )?)?;
            }
            assert_eq!(exposed_frame(&mut input).await?.sequence, start + 5);
        }
        let mut input = frames.subscribe();
        drop(frames);
        assert!(exposed_frame(&mut input).await.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn interruption_during_capture_still_releases_the_device() {
        let (tx, rx) = oneshot::channel();
        let (opened, ready) = oneshot::channel();
        let mut stopped = false;
        let worker = capture_and_stop(
            tx,
            async {
                opened.send(()).unwrap();
                std::future::pending().await
            },
            async {
                stopped = true;
                Ok(())
            },
        );
        let (result, ()) = tokio::join!(worker, async {
            ready.await.unwrap();
            drop(rx);
        });
        result.unwrap();
        assert!(stopped);
    }

    #[tokio::test]
    async fn release_failure_survives_cancellation_before_or_during_stop() {
        let (tx, rx) = oneshot::channel();
        drop(rx);
        let stopped = capture_and_stop(tx, std::future::pending(), async {
            Err("driver timeout".into())
        })
        .await;
        assert_eq!(stopped.unwrap_err().to_string(), "driver timeout");

        let (tx, rx) = oneshot::channel();
        let stopped = capture_and_stop(tx, async { Err("no frame".into()) }, async {
            drop(rx);
            Err("driver timeout".into())
        })
        .await;
        assert_eq!(stopped.unwrap_err().to_string(), "driver timeout");
    }
}

use super::{check_mp4, check_mp4_pixels, config, frame};
use roomkit::{
    AttachChannelOptions, ChannelError, CreateRoomOptions, RoomKit, RoomKitOptions, VideoChannel,
    VideoChannelOptions,
    model::{ChannelId, Metadata, ParticipantId, RoomId},
    video::{
        FilterContext, VideoBackend, VideoFilterProvider, VideoFrame, VideoFuture,
        VideoJoinOptions, VideoOutput, VideoPipelineConfig, VideoReceivedCallback, VideoSession,
        VideoSessionOptions, VideoSessionState,
    },
};
use roomkit_providers_ffmpeg::{FfmpegVideoRecorder, FfmpegVideoResizer};
use roomkit_providers_overlay::{
    CensorVideoFilter, CensorVideoFilterOptions, WatermarkFilter, WatermarkFilterOptions,
};
use std::{
    path::PathBuf,
    sync::{Arc, OnceLock},
};
use tempfile::TempDir;

#[derive(Default)]
struct Camera(OnceLock<VideoReceivedCallback>);
impl VideoBackend for Camera {
    fn name(&self) -> &'static str {
        "camera"
    }
    fn connect<'a>(
        &'a self,
        room: &'a RoomId,
        person: &'a ParticipantId,
        channel: &'a ChannelId,
        _: Option<Metadata>,
    ) -> VideoFuture<'a, Arc<VideoSession>> {
        Box::pin(async move {
            Ok(Arc::new(VideoSession::new(
                "camera".into(),
                room.clone(),
                person.clone(),
                channel.clone(),
                VideoSessionOptions {
                    state: VideoSessionState::Active,
                    ..Default::default()
                },
            )))
        })
    }
    fn on_video_received(&self, callback: VideoReceivedCallback) {
        assert!(self.0.set(callback).is_ok());
    }
    fn send_video<'a>(&'a self, _: &'a VideoSession, _: VideoOutput) -> VideoFuture<'a> {
        Box::pin(async { Ok(()) })
    }
    fn disconnect<'a>(&'a self, _: &'a VideoSession) -> VideoFuture<'a> {
        Box::pin(async { Ok(()) })
    }
}

async fn record(
    dir: &TempDir,
    options: VideoPipelineConfig,
    source: &VideoFrame,
) -> Result<PathBuf, ChannelError> {
    let kit = RoomKit::new(RoomKitOptions::default());
    let id = ChannelId::new("video")?;
    let backend = Arc::new(Camera::default());
    let pipeline = VideoPipelineConfig {
        recorder: Some(Arc::new(FfmpegVideoRecorder::default())),
        recording_config: Some(config(dir)),
        ..options
    };
    let channel = VideoChannel::new(
        id.clone(),
        Arc::<Camera>::clone(&backend),
        VideoChannelOptions {
            pipeline: Some(pipeline),
            ..Default::default()
        },
    );
    kit.register_channel(channel)?;
    let room = kit.create_room(CreateRoomOptions::default()).await?;
    kit.attach_channel(&room.id, &id, AttachChannelOptions::default())
        .await?;
    let session = kit.join(&room.id, &id, VideoJoinOptions::default()).await?;
    let received = backend.0.get().unwrap();
    for _ in 0..12 {
        received(Arc::clone(&session), source.clone());
    }
    kit.leave(&session).await?;
    let mut files = std::fs::read_dir(dir.path())?;
    let path = files.next().unwrap()?.path();
    assert!(files.next().is_none());
    kit.close().await?;
    Ok(path)
}

#[tokio::test]
async fn leaving_a_room_finalizes_the_processed_video() -> Result<(), ChannelError> {
    let dir = TempDir::new()?;
    let pipeline = VideoPipelineConfig {
        resizer: Some(Arc::new(FfmpegVideoResizer::new(34, 18, true)?)),
        ..Default::default()
    };
    let path = record(&dir, pipeline, &frame(68, 36)).await?;
    check_mp4(&path, 34, 18, 12)
}

struct PersonDetector;
impl VideoFilterProvider for PersonDetector {
    fn name(&self) -> &'static str {
        "test-person"
    }

    fn filter(
        &self,
        frame: &VideoFrame,
        context: &mut FilterContext,
    ) -> Result<VideoFrame, ChannelError> {
        context.labels_detected.insert("Person".into());
        Ok(frame.clone())
    }
}

#[tokio::test]
async fn recorded_frames_show_the_watermark_over_black_instead_of_the_camera()
-> Result<(), ChannelError> {
    let dir = TempDir::new()?;
    let censor = CensorVideoFilter::new(
        ["person".to_owned()].into(),
        CensorVideoFilterOptions::default(),
    );
    let mark = WatermarkFilter::new(WatermarkFilterOptions {
        position: "top-left".into(),
        text: "TEST {frame}".into(),
        bg_color: Some([255; 3]),
        ..Default::default()
    })?;
    let pipeline = VideoPipelineConfig {
        filters: vec![Arc::new(PersonDetector), Arc::new(censor), Arc::new(mark)],
        ..Default::default()
    };
    let path = record(&dir, pipeline, &frame(320, 160)).await?;
    check_mp4_pixels(&path, 320, 160, 12, |image| {
        let luma = image.data(0);
        let stride = image.stride(0);
        assert!(luma[12 * stride + 12] > 200, "missing watermark");
        assert!(luma[140 * stride + 100] < 30, "unmasked camera");
    })
}

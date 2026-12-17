use super::{check_mp4, config, frame};
use roomkit::{
    AttachChannelOptions, ChannelError, CreateRoomOptions, RoomKit, RoomKitOptions, VideoChannel,
    VideoChannelOptions,
    model::{ChannelId, Metadata, ParticipantId, RoomId},
    video::{
        VideoBackend, VideoFuture, VideoJoinOptions, VideoOutput, VideoPipelineConfig,
        VideoReceivedCallback, VideoSession, VideoSessionOptions, VideoSessionState,
    },
};
use roomkit_providers_ffmpeg::{FfmpegVideoRecorder, FfmpegVideoResizer};
use std::sync::{Arc, OnceLock};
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

#[tokio::test]
async fn leaving_a_room_finalizes_the_processed_video() -> Result<(), ChannelError> {
    let dir = TempDir::new()?;
    let kit = RoomKit::new(RoomKitOptions::default());
    let id = ChannelId::new("video")?;
    let backend = Arc::new(Camera::default());
    let pipeline = VideoPipelineConfig {
        resizer: Some(Arc::new(FfmpegVideoResizer::new(34, 18, true)?)),
        recorder: Some(Arc::new(FfmpegVideoRecorder::default())),
        recording_config: Some(config(&dir)),
        ..Default::default()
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
        received(Arc::clone(&session), frame(68, 36));
    }
    kit.leave(&session).await?;
    let mut files = std::fs::read_dir(dir.path())?;
    let path = files.next().unwrap()?.path();
    assert!(files.next().is_none());
    check_mp4(&path, 34, 18, 12)?;
    kit.close().await?;
    Ok(())
}

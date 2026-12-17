//! Display only frames that went through a RoomKit video channel.
#![expect(clippy::print_stdout, reason = "report capture mode and controls")]

#[path = "webcam/preview.rs"]
mod preview;

use roomkit_providers_object_detection::{ObjectDetectorConfig, OnnxObjectDetectorFilter};
use std::{path::PathBuf, sync::Arc};

use roomkit::{
    AttachChannelOptions, ChannelError, CreateRoomOptions, HookOptions, HookTrigger, RoomKit,
    RoomKitOptions, VideoChannel, VideoChannelOptions,
    model::{ChannelId, HookResult, RoomContext, hook::AllowOptions},
    video::{VideoDetectionEvent, VideoJoinOptions, VideoPipelineConfig},
};
use roomkit_providers_local_video::LocalVideoBackend;
use tokio::sync::watch;

#[tokio::main]
async fn main() -> Result<(), ChannelError> {
    let Some(options) = preview::Options::parse()? else {
        return Ok(());
    };

    let kit = RoomKit::new(RoomKitOptions::default());
    let camera = Arc::new(LocalVideoBackend::new(options.camera)?);
    let id = ChannelId::new("webcam")?;
    let channel = VideoChannel::new(
        id.clone(),
        Arc::<LocalVideoBackend>::clone(&camera),
        options.detection.channel_options(&kit)?,
    );

    // Keep just the latest processed frame if the display falls behind.
    let (latest, frames) = watch::channel(None);
    channel.add_media_tap(Arc::new(move |_, frame| {
        latest.send_replace(Some(frame));
    }));
    kit.register_channel(channel)?;
    let room = kit.create_room(CreateRoomOptions::default()).await?;
    kit.attach_channel(&room.id, &id, AttachChannelOptions::default())
        .await?;
    let session = kit.join(&room.id, &id, VideoJoinOptions::default()).await?;

    let result = if options.check {
        println!("Video session joined. Checking RGB display without opening a camera.");
        preview::check()
    } else {
        println!(
            "Opening camera {}. Press Esc or Ctrl+C to quit.",
            options.camera.device
        );
        async {
            let state = session.state.subscribe();
            camera.start_capture(&session).await?;
            preview::show(&options, frames, state).await
        }
        .await
    };
    let left = kit.leave(&session).await;
    kit.close().await?;
    left?;
    result
}

#[derive(Default)]
struct DetectionOptions {
    kind: Option<String>,
    path: Option<PathBuf>,
    every: Option<u32>,
    threshold: Option<f64>,
}

impl DetectionOptions {
    fn channel_options(&self, kit: &RoomKit) -> Result<VideoChannelOptions, ChannelError> {
        let Some(kind) = self.kind.as_deref() else {
            if self.path.is_some() || self.every.is_some() || self.threshold.is_some() {
                return Err("model and sampling options require --detector".into());
            }
            return Ok(VideoChannelOptions::default());
        };
        let path = self
            .path
            .as_ref()
            .ok_or("--detector requires --model PATH")?;
        let mut config = match kind {
            "yolo26" => ObjectDetectorConfig::yolo26(path),
            "rf-detr" => ObjectDetectorConfig::rf_detr_nano(path),
            _ => return Err("expected --detector yolo26 or rf-detr".into()),
        };
        config.draw_boxes = true;
        config.every_n_frames = self.every.unwrap_or(5);
        config.confidence = self.threshold.unwrap_or(config.confidence);
        let filter = OnnxObjectDetectorFilter::new(config)?;
        println!("Local detector {kind} ready. Reporting category appearances.");
        kit.hook(
            HookTrigger::OnVideoDetection,
            |event: VideoDetectionEvent, _: RoomContext| {
                println!(
                    "Frame {} | {} appeared ({:.0}%)",
                    event.frame_sequence,
                    event.labels.join(", "),
                    event.confidence * 100.0
                );
                std::future::ready(HookResult::allow(AllowOptions::default()))
            },
            HookOptions {
                execution: roomkit::HookExecution::Async,
                ..Default::default()
            },
        )?;
        Ok(VideoChannelOptions {
            pipeline: Some(VideoPipelineConfig {
                filters: vec![Arc::new(filter)],
                ..Default::default()
            }),
            ..Default::default()
        })
    }
}

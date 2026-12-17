//! Exercise capture, the filter, the media tap and typed hooks without a physical camera.
use super::*;
use roomkit::{
    ChannelError, HookExecution, HookOptions, HookTrigger,
    model::{HookResult, RoomContext, hook::AllowOptions},
    video::{VideoDetectionEvent, VideoPipelineConfig},
};
use roomkit_providers_object_detection::{ObjectDetectorConfig, OnnxObjectDetectorFilter};
use std::time::Duration;

fn replay(photo: &image::RgbImage) -> Arc<LocalVideoBackend> {
    let mut camera = backend();
    let photo = Arc::new(photo.clone());
    camera.open = Arc::new(move |_, _| {
        let image = Arc::clone(&photo);
        let mut sequence = 0;
        Ok(Box::new(move || {
            let visible = matches!(sequence, 0 | 1 | 3);
            sequence += 1;
            Ok(Rgb {
                width: image.width(),
                height: image.height(),
                data: if visible {
                    image.as_raw().clone()
                } else {
                    vec![0; image.as_raw().len()]
                },
            })
        }))
    });
    Arc::new(camera)
}

#[tokio::test]
#[ignore = "needs local ONNX Community exports and a bus photo with people"]
async fn camera_replay_reports_appearances_through_roomkit() -> Result<(), ChannelError> {
    let photo = image::open(std::env::var("BUS_JPEG")?)?.into_rgb8();
    for cfg in [
        ObjectDetectorConfig::yolo26(std::env::var("YOLO26_ONNX")?),
        ObjectDetectorConfig::rf_detr_nano(std::env::var("RF_DETR_ONNX")?),
    ] {
        verify(&photo, cfg).await?;
    }
    Ok(())
}

async fn verify(
    photo: &image::RgbImage,
    mut config: ObjectDetectorConfig,
) -> Result<(), ChannelError> {
    let kit = RoomKit::new(RoomKitOptions::default());
    let (send, mut events) = mpsc::unbounded_channel();
    kit.hook(
        HookTrigger::OnVideoDetection,
        move |event: VideoDetectionEvent, _: RoomContext| {
            if event.labels == ["bus"] {
                drop(send.send(event));
            }
            std::future::ready(HookResult::allow(AllowOptions::default()))
        },
        HookOptions {
            execution: HookExecution::Async,
            ..Default::default()
        },
    )?;
    let camera = replay(photo);
    config.draw_boxes = true;
    let id = ChannelId::new("camera")?;
    let channel = VideoChannel::new(
        id.clone(),
        Arc::<LocalVideoBackend>::clone(&camera),
        VideoChannelOptions {
            pipeline: Some(VideoPipelineConfig {
                filters: vec![Arc::new(OnnxObjectDetectorFilter::new(config)?)],
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    let (tap, mut frames) = mpsc::unbounded_channel();
    channel.add_media_tap(Arc::new(move |_, frame| {
        if frame.sequence == 0 {
            drop(tap.send(frame.data));
        }
    }));
    kit.register_channel(channel)?;
    let room = kit.create_room(CreateRoomOptions::default()).await?;
    kit.attach_channel(&room.id, &id, AttachChannelOptions::default())
        .await?;
    let session = kit.join(&room.id, &id, VideoJoinOptions::default()).await?;
    camera.start_capture(&session).await?;
    for sequence in [0, 3] {
        let event = tokio::time::timeout(Duration::from_secs(15), events.recv())
            .await?
            .unwrap();
        assert_eq!(event.frame_sequence, sequence);
        assert_eq!(event.session.unwrap().id, session.id);
    }
    let preview = tokio::time::timeout(Duration::from_secs(5), frames.recv())
        .await?
        .unwrap();
    assert_eq!(preview.len(), photo.as_raw().len());
    assert!(
        preview.as_ref() != photo.as_raw().as_slice(),
        "expected the overlay on the media tap"
    );
    kit.leave(&session).await?;
    kit.close().await?;
    Ok(())
}

//! Exercise capture, the filter, the media tap and typed hooks without a physical camera.
use super::*;
use roomkit::{
    ChannelError, HookExecution, HookOptions, HookTrigger,
    model::{HookResult, RoomContext, hook::AllowOptions},
    video::{VideoDetectionEvent, VideoPipelineConfig},
};
use roomkit_providers_object_detection::{ObjectDetectorConfig, OnnxObjectDetectorFilter};
use std::time::Duration;

fn replay(photo: &image::RgbImage, tracking: bool) -> Arc<LocalVideoBackend> {
    let mut camera = backend();
    let photo = Arc::new(photo.clone());
    camera.open = Arc::new(move |_, _| {
        let image = Arc::clone(&photo);
        let mut sequence = 0;
        Ok(Box::new(move || {
            let mut data = match sequence {
                0 | 1 | 3 => image.as_raw().clone(),
                _ => vec![0; image.as_raw().len()],
            };
            if sequence == 0 && tracking {
                // Reveal the people on the right only on the second observation.
                let width = image.width() as usize * 3;
                for row in data.chunks_exact_mut(width) {
                    row[width / 2..].fill(0);
                }
            }
            sequence += 1;
            Ok(Rgb {
                width: image.width(),
                height: image.height(),
                data,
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
        verify(&photo, cfg.clone(), false).await?;
        verify(&photo, cfg, true).await?;
    }
    Ok(())
}

async fn verify(
    photo: &image::RgbImage,
    mut config: ObjectDetectorConfig,
    tracking: bool,
) -> Result<(), ChannelError> {
    let kit = RoomKit::new(RoomKitOptions::default());
    let (send, mut events) = mpsc::unbounded_channel();
    kit.hook(
        HookTrigger::OnVideoDetection,
        move |event: VideoDetectionEvent, _: RoomContext| {
            if event.labels == [if tracking { "person" } else { "bus" }] {
                drop(send.send(event));
            }
            std::future::ready(HookResult::allow(AllowOptions::default()))
        },
        HookOptions {
            execution: HookExecution::Async,
            ..Default::default()
        },
    )?;
    let camera = replay(photo, tracking);
    config.draw_boxes = true;
    let detector = OnnxObjectDetectorFilter::new(config)?;
    let detector = if tracking {
        detector.with_tracking()
    } else {
        detector
    };
    let id = ChannelId::new("camera")?;
    let channel = VideoChannel::new(
        id.clone(),
        Arc::<LocalVideoBackend>::clone(&camera),
        VideoChannelOptions {
            pipeline: Some(VideoPipelineConfig {
                filters: vec![Arc::new(detector)],
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    let (tap, mut frames) = mpsc::unbounded_channel();
    channel.add_media_tap(Arc::new(move |_, frame| {
        if frame.sequence == 1 {
            drop(tap.send(frame.data));
        }
    }));
    kit.register_channel(channel)?;
    let room = kit.create_room(CreateRoomOptions::default()).await?;
    kit.attach_channel(&room.id, &id, AttachChannelOptions::default())
        .await?;
    let session = kit.join(&room.id, &id, VideoJoinOptions::default()).await?;
    camera.start_capture(&session).await?;
    let mut categories = Vec::new();
    let mut tracks = std::collections::HashMap::new();
    while !categories.contains(&3) {
        let event = tokio::time::timeout(Duration::from_secs(15), events.recv())
            .await?
            .unwrap();
        assert_eq!(event.session.unwrap().id, session.id);
        match event.kind.as_str() {
            "object" => categories.push(event.frame_sequence),
            "object_track" if tracking => {
                let id = event.metadata["track_id"].as_u64().unwrap();
                assert!(tracks.insert(id, event.frame_sequence).is_none());
            }
            _ => panic!("unexpected event kind {}", event.kind),
        }
    }
    assert_eq!(categories, [0, 3]);
    if tracking {
        assert!(tracks.values().any(|&n| n == 0));
        assert!(tracks.values().any(|&n| n == 1));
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

#[tokio::test]
#[ignore = "needs the dynamic YuNet export and the bus photo"]
async fn yunet_blurs_the_frame_delivered_to_the_media_tap() -> Result<(), ChannelError> {
    use roomkit_providers_object_detection::YuNetConfig;

    let image = image::open(std::env::var("BUS_JPEG")?)?.into_rgb8();
    let camera = replay(&image, false);
    let mut config = YuNetConfig::new(std::env::var("YUNET_ONNX")?);
    config.blur_faces = true;
    let detector = OnnxObjectDetectorFilter::yunet(config)?.with_tracking();
    let kit = RoomKit::new(RoomKitOptions::default());
    let (send, mut events) = mpsc::unbounded_channel();
    kit.hook(
        HookTrigger::OnVideoDetection,
        move |event: VideoDetectionEvent, _: RoomContext| {
            if event.kind == "object_track" && event.labels == ["face"] {
                drop(send.send(event));
            }
            std::future::ready(HookResult::allow(AllowOptions::default()))
        },
        HookOptions {
            execution: HookExecution::Async,
            ..Default::default()
        },
    )?;
    let id = ChannelId::new("camera")?;
    let channel = VideoChannel::new(
        id.clone(),
        Arc::<LocalVideoBackend>::clone(&camera),
        VideoChannelOptions {
            pipeline: Some(VideoPipelineConfig {
                filters: vec![Arc::new(detector)],
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    let (tap, mut frames) = mpsc::unbounded_channel();
    channel.add_media_tap(Arc::new(move |_, frame| {
        if frame.sequence == 0 {
            drop(tap.send(frame));
        }
    }));
    kit.register_channel(channel)?;
    let room = kit.create_room(CreateRoomOptions::default()).await?;
    kit.attach_channel(&room.id, &id, AttachChannelOptions::default())
        .await?;
    let session = kit.join(&room.id, &id, VideoJoinOptions::default()).await?;
    camera.start_capture(&session).await?;
    let frame = tokio::time::timeout(Duration::from_secs(10), frames.recv())
        .await?
        .unwrap();
    let mut ids = std::collections::HashSet::new();
    for _ in 0..2 {
        let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
            .await?
            .unwrap();
        assert_eq!(event.frame_sequence, frame.sequence);
        assert_eq!(event.session.unwrap().id, session.id);
        assert!(ids.insert(event.metadata["track_id"].as_u64().unwrap()));
        let region = serde_json::from_value(event.metadata["box"].clone())?;
        assert_face_smoothed(&image, &frame.data, region);
    }
    kit.leave(&session).await?;
    kit.close().await?;
    Ok(())
}

fn assert_face_smoothed(
    image: &image::RgbImage,
    output: &[u8],
    [left, top, right, bottom]: [u32; 4],
) {
    let source = image.as_raw();
    let stride = image.width() as usize * 3;
    assert_eq!(output.len(), source.len());
    assert_eq!(&output[..stride], &source[..stride]);
    let detail = |pixels: &[u8]| -> u64 {
        (top..bottom)
            .map(|y| {
                let offset = y as usize * stride;
                let row = &pixels[offset + left as usize * 3..offset + right as usize * 3];
                row.iter()
                    .zip(row.iter().skip(3))
                    .map(|(a, b)| u64::from(a.abs_diff(*b)))
                    .sum::<u64>()
            })
            .sum()
    };
    assert!(
        detail(output) * 2 < detail(source),
        "face detail should be substantially reduced"
    );
}

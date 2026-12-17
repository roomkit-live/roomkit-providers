use super::*;
use roomkit::{
    HookTrigger, RoomKitOptions,
    model::ParticipantId,
    video::{VideoFrameOptions, VideoOutput, VideoReceivedCallback, VideoSessionOptions},
};
use std::sync::OnceLock;

#[test]
fn stream_is_explicit_and_the_interval_is_positive() {
    use crate::{Mode, webcam_mode};
    assert!(matches!(
        webcam_mode(&["--webcam".into()]),
        Some((Mode::Webcam, false))
    ));
    for args in [
        ["--webcam-stream", "--profile"],
        ["--profile", "--webcam-stream"],
    ] {
        assert!(matches!(
            webcam_mode(&args.map(Into::into)),
            Some((Mode::WebcamStream, true))
        ));
    }
    assert!(webcam_mode(&["--webcam".into(), "--webcam-stream".into()]).is_none());
    assert!(matches!(
        webcam_mode(&["--webcam-people".into(), "--profile".into()]),
        Some((Mode::WebcamPeople, true))
    ));
    assert_eq!(interval(Err(env::VarError::NotPresent)).unwrap(), 2000);
    assert_eq!(interval(Ok("750".into())).unwrap(), 750);
    for value in ["0", "-1", "one"] {
        assert!(interval(Ok(value.into())).is_err());
    }
}

struct Vision;
impl VisionProvider for Vision {
    fn analyze_frame<'a>(
        &'a self,
        frame: &'a VideoFrame,
        _: Option<&'a str>,
        _: Option<&'a Metadata>,
    ) -> VideoFuture<'a, VisionResult> {
        Box::pin(async move {
            tokio::task::yield_now().await;
            let description = match frame.sequence {
                0 => "red",
                2 => "blue",
                _ => return Err("provider request data".into()),
            };
            Ok(VisionResult::new(description.into()))
        })
    }
}

pub(super) fn frame(sequence: u64, timestamp_ms: f64) -> Result<VideoFrame, ChannelError> {
    Ok(VideoFrame::new(
        vec![1].into(),
        VideoFrameOptions {
            sequence,
            timestamp_ms: Some(timestamp_ms),
            ..Default::default()
        },
    )?)
}

#[tokio::test]
async fn slow_vision_never_queues_old_frames() -> Result<(), ChannelError> {
    let pipeline = options(Arc::new(Vision), 2000, false).pipeline.unwrap();
    let vision = pipeline.vision.unwrap();
    let input = frame(0, 0.)?;
    let mut first = vision.analyze_frame(&input, None, None);
    assert!(futures_util::poll!(&mut first).is_pending());
    assert!(
        vision
            .analyze_frame(&frame(1, 2000.)?, None, None)
            .await
            .is_err()
    );
    assert_eq!(first.await.unwrap().description, "red");
    assert_eq!(
        vision
            .analyze_frame(&frame(2, 4000.)?, None, None)
            .await
            .unwrap()
            .description,
        "blue"
    );
    Ok(())
}

#[derive(Default)]
struct Camera(OnceLock<VideoReceivedCallback>);
impl VideoBackend for Camera {
    fn name(&self) -> &'static str {
        "test camera"
    }
    fn connect<'a>(
        &'a self,
        room: &'a RoomId,
        participant: &'a ParticipantId,
        channel: &'a ChannelId,
        _: Option<Metadata>,
    ) -> VideoFuture<'a, Arc<VideoSession>> {
        Box::pin(async move {
            Ok(Arc::new(VideoSession::new(
                "camera".into(),
                room.clone(),
                participant.clone(),
                channel.clone(),
                VideoSessionOptions {
                    state: roomkit::video::VideoSessionState::Active,
                    ..Default::default()
                },
            )))
        })
    }
    fn on_video_received(&self, input: VideoReceivedCallback) {
        drop(self.0.set(input));
    }
    fn disconnect<'a>(&'a self, _: &'a VideoSession) -> VideoFuture<'a> {
        Box::pin(async { Ok(()) })
    }
    fn send_video<'a>(&'a self, _: &'a VideoSession, _: VideoOutput) -> VideoFuture<'a> {
        Box::pin(async { Ok(()) })
    }
}

async fn view(kit: &RoomKit, room: &RoomId) -> Result<Option<String>, ChannelError> {
    roomkit::testing::idle(kit).await;
    let wiring = kit.turn_executor().wiring();
    let context = wiring
        .hook_context(room, HookTrigger::OnVisionResult, None)
        .await
        .ok_or("missing room")?;
    Ok(wiring.build_room_vision_loader()(context).await?)
}

async fn ask(kit: &RoomKit, tool: &dyn Tool) -> Result<String, ToolError> {
    roomkit::testing::idle(kit).await;
    match tool
        .handler("describe_webcam".into(), Metadata::new())
        .await?
    {
        ToolResult::Text(note) => Ok(note),
        ToolResult::Json(_) | ToolResult::Parts(_) => {
            panic!("the voice assistant should receive text only")
        }
    }
}

#[tokio::test]
async fn live_views_reach_the_assistant_only_through_the_tool() -> Result<(), ChannelError> {
    let kit = RoomKit::new(RoomKitOptions::default());
    let voice = kit.create_room(CreateRoomOptions::default()).await?.id;
    let camera = Arc::new(Camera::default());
    let (session, tool) = join(
        &kit,
        Arc::<Camera>::clone(&camera),
        options(Arc::new(Vision), 2000, false),
        None,
    )
    .await?;
    let stream = Webcam::Stream {
        session: Arc::clone(&session),
        tool,
        people_only: false,
    };
    let Some(ToolEntry::Tool(tool)) = stream.configure(&mut String::new()) else {
        panic!("missing webcam tool")
    };
    let receive = camera.0.get().ok_or("camera not attached")?;
    assert!(ask(&kit, tool.as_ref()).await.is_err());
    receive(Arc::clone(&session), frame(0, 0.)?);
    assert!(view(&kit, &voice).await?.is_none());
    let red = view(&kit, &session.room_id).await?.ok_or("no red view")?;
    assert!(red.contains("Description: red"));
    assert_eq!(ask(&kit, tool.as_ref()).await?, red);
    receive(Arc::clone(&session), frame(1, 1999.)?);
    assert_eq!(ask(&kit, tool.as_ref()).await?, red);
    receive(Arc::clone(&session), frame(2, 2000.)?);
    let blue = ask(&kit, tool.as_ref()).await?;
    assert!(blue.contains("Description: blue") && !blue.contains("Description: red"));
    assert!(view(&kit, &voice).await?.is_none());
    receive(Arc::clone(&session), frame(3, 4000.)?);
    assert!(ask(&kit, tool.as_ref()).await.is_err());
    receive(session, frame(0, 6000.)?);
    assert!(ask(&kit, tool.as_ref()).await.is_ok());
    stream.close(&kit).await?;
    assert!(ask(&kit, tool.as_ref()).await.is_err());
    kit.close().await?;
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "requires YOLO26_ONNX and BUS_JPEG"]
async fn people_are_counted_locally_without_automatic_voice_notes() -> Result<(), ChannelError> {
    let kit = RoomKit::new(RoomKitOptions::default());
    let voice = kit.create_room(CreateRoomOptions::default()).await?.id;
    let camera = Arc::new(Camera::default());
    let monitor = people::Monitor::with_model(env::var("YOLO26_ONNX")?.into(), false)?;
    let (session, tool) = join(
        &kit,
        Arc::<Camera>::clone(&camera),
        monitor.options(),
        Some(monitor),
    )
    .await?;
    let stream = Webcam::Stream {
        session: Arc::clone(&session),
        tool,
        people_only: true,
    };
    let Some(ToolEntry::Tool(tool)) = stream.configure(&mut String::new()) else {
        panic!("missing camera tool")
    };
    let receive = camera.0.get().ok_or("camera not attached")?;
    let photo = image::open(env::var("BUS_JPEG")?)?.into_rgb8();
    let feed = |sequence, data| -> Result<(), ChannelError> {
        let input = VideoFrame::new(
            data,
            VideoFrameOptions {
                sequence,
                codec: "raw_rgb24".into(),
                width: photo.width(),
                height: photo.height(),
                ..Default::default()
            },
        )?;
        receive(Arc::clone(&session), input);
        Ok(())
    };
    assert!(ask(&kit, tool.as_ref()).await.is_err());
    for sequence in 0..4 {
        tokio::time::advance(std::time::Duration::from_millis(250)).await;
        let data = if sequence < 2 {
            vec![0; photo.as_raw().len()]
        } else {
            photo.as_raw().clone()
        };
        feed(sequence, data.into())?;
        if sequence == 1 {
            assert!(ask(&kit, tool.as_ref()).await?.contains("now: 0"));
        }
    }
    assert!(view(&kit, &voice).await?.is_none());
    assert!(view(&kit, &session.room_id).await?.is_none());
    let answer = ask(&kit, tool.as_ref()).await?;
    assert!(answer.contains("rose from 0 to"), "{answer}");
    assert!(!answer.contains("track_id") && !answer.contains("bus"));
    tokio::time::advance(std::time::Duration::from_secs(2)).await;
    assert!(ask(&kit, tool.as_ref()).await.is_err());
    stream.close(&kit).await?;
    assert!(ask(&kit, tool.as_ref()).await.is_err());
    kit.close().await?;
    Ok(())
}

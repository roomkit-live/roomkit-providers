//! Record one participant through two RoomKit channels and read back the MP4.
#![expect(
    clippy::print_stdout,
    reason = "show capture controls and the finished MP4"
)]

#[path = "room_media_recorder/check.rs"]
mod check;
#[path = "room_media_recorder/preview.rs"]
mod preview;
#[path = "room_media_recorder/subtitles.rs"]
mod subtitles;

use roomkit::{
    AttachChannelOptions, ChannelError, CreateRoomOptions, RoomKit, RoomKitOptions,
    StopRoomRecordingOptions, VideoChannel, VideoChannelOptions, VoiceChannel, VoiceChannelOptions,
    framework_aware,
    model::{ChannelId, ParticipantId, RoomId},
    recorder::{MediaRecordingConfig, RoomRecorderBinding},
    video::{VideoBackend, VideoJoinOptions, VideoSession, VideoSessionState},
    voice::{JoinOptions, VoiceBackend, VoiceChannelSession, VoiceSession, VoiceSessionOptions},
};
use roomkit_providers_ffmpeg::FfmpegMediaRecorder;
use roomkit_providers_local_audio::{AudioDevice, LocalAudioBackend, LocalAudioOptions};
use roomkit_providers_local_video::{LocalVideoBackend, LocalVideoOptions};
use std::{env, path::Path, sync::Arc, time::Duration};

const USAGE: &str =
    "room_media_recorder --check | --encrypted-output DIR [--device INDEX] [--duration SECONDS] [--subtitles] [--preview]
For local subtitles set STT_MODEL to a Cohere Transcribe GGUF and optionally STT_LANGUAGE.
Only use an existing directory on encrypted storage. Default camera 0, duration 10 seconds.";

#[tokio::main]
async fn main() -> Result<(), ChannelError> {
    let args: Vec<_> = env::args().skip(1).collect();
    ffmpeg_next::util::log::set_level(ffmpeg_next::util::log::Level::Error);
    match args.as_slice() {
        [] => println!("{USAGE}"),
        [arg] if arg == "--help" => println!("{USAGE}"),
        [arg] if arg == "--check" => {
            // No private inputs. Simulate encrypted storage for this disposable fixture.
            let dir = tempfile::tempdir()?;
            record(dir.path(), &Source::Check(check::Camera::default().into())).await?;
        }
        [flag, dir, options @ ..] if flag == "--encrypted-output" && Path::new(dir).is_dir() => {
            record(Path::new(dir), &Source::live(options)?).await?;
        }
        _ => return Err(USAGE.into()),
    }
    Ok(())
}

enum Source {
    Check(Arc<check::Camera>),
    Live(Arc<LocalVideoBackend>, Duration, bool, bool),
}

impl Source {
    fn live(args: &[String]) -> Result<Self, ChannelError> {
        let mut options = LocalVideoOptions::default();
        let mut seconds = 10_u32;
        let (mut subtitles, mut preview) = (false, false);
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--device" => options.device = args.next().ok_or(USAGE)?.parse()?,
                "--duration" => seconds = args.next().ok_or(USAGE)?.parse()?,
                "--subtitles" => subtitles = true,
                "--preview" => preview = true,
                _ => return Err(USAGE.into()),
            }
        }
        if seconds == 0 {
            return Err("duration must be positive".into());
        }
        println!("Opening camera {} and microphone.", options.device);
        Ok(Self::Live(
            Arc::new(LocalVideoBackend::new(options)?),
            Duration::from_secs(seconds.into()),
            subtitles,
            preview,
        ))
    }

    fn backend(&self) -> Arc<dyn VideoBackend> {
        match self {
            Self::Check(camera) => Arc::<check::Camera>::clone(camera),
            Self::Live(camera, ..) => Arc::<LocalVideoBackend>::clone(camera),
        }
    }

    async fn capture(
        &self,
        mic: &LocalAudioBackend,
        voice: &Arc<VoiceSession>,
        input: &VoiceChannelSession,
        video: &Arc<VideoSession>,
        captions: Option<&roomkit::video::OverlayFilter>,
        frames: Option<tokio::sync::watch::Receiver<Option<roomkit::video::VideoFrame>>>,
    ) -> Result<(), ChannelError> {
        match self {
            Self::Check(camera) => {
                camera
                    .send(video, input, captions.ok_or("missing test overlay")?)
                    .await
            }
            Self::Live(camera, duration, ..) => {
                camera.start_capture(video).await?;
                mic.accept_shared(Arc::clone(voice), Arc::new(())).await?;
                println!(
                    "Recording for {} s. Clap once to check synchronization. Press Ctrl+C to finish early.",
                    duration.as_secs()
                );
                let mut state = video.state.subscribe();
                tokio::select! {
                    result=preview::show(frames)=>result,
                    () = tokio::time::sleep(*duration) => Ok(()),
                    stopped = tokio::signal::ctrl_c() => Ok(stopped?),
                    _ = state.wait_for(|s| *s == VideoSessionState::Ended) => Err("camera disconnected".into()),
                    ended = input.wait() => { ended?; Err("microphone disconnected".into()) }
                }
            }
        }
    }
}

async fn record(dir: &Path, source: &Source) -> Result<(), ChannelError> {
    let kit = RoomKit::new(RoomKitOptions::default());
    let config = MediaRecordingConfig {
        storage: dir.to_str().ok_or("invalid output path")?.to_owned(),
        storage_encrypted_at_rest: true,
        ..Default::default()
    };
    let binding = RoomRecorderBinding::new(Arc::new(FfmpegMediaRecorder::new()), config);
    let room = kit
        .create_room(CreateRoomOptions {
            recorders: vec![binding],
            ..Default::default()
        })
        .await?;
    let captured = capture(&kit, &room.id, source).await;
    let results = kit
        .stop_room_recording(&room.id, StopRoomRecordingOptions::default())
        .await;
    let closed = kit.close().await;
    let results = results?;
    if let [result] = results.as_slice()
        && result.size_bytes > 0
    {
        println!("MP4 | {} ({} bytes)", result.url, result.size_bytes);
    }
    captured?;
    closed?;
    let [result] = results.as_slice() else {
        return Err("expected one room recording".into());
    };
    check::read_back(result, matches!(source, Source::Check(_)))
}

async fn capture(kit: &RoomKit, room: &RoomId, source: &Source) -> Result<(), ChannelError> {
    let audio_id = ChannelId::new("microphone")?;
    let video_id = ChannelId::new("webcam")?;
    let mic = Arc::new(LocalAudioBackend::new(LocalAudioOptions {
        input_device: env::var("AUDIO_INPUT_DEVICE").ok().map(AudioDevice::Name),
        ..Default::default()
    })?);
    let mut audio_options = VoiceChannelOptions {
        backend: Some(Arc::<LocalAudioBackend>::clone(&mic)),
        ..Default::default()
    };
    let mut video_options = VideoChannelOptions::default();
    let captions = if matches!(source, Source::Check(_) | Source::Live(_, _, true, _)) {
        Some(subtitles::configure(
            kit,
            room,
            source,
            &mut audio_options,
            &mut video_options,
        )?)
    } else {
        None
    };
    let voice = VoiceChannel::new(audio_id.clone(), audio_options)?;
    kit.register_channel(framework_aware(voice.clone()))?;
    let camera = VideoChannel::new(video_id.clone(), source.backend(), video_options);
    let frames = matches!(source, Source::Live(_, _, _, true)).then(|| preview::subscribe(&camera));
    kit.register_channel(camera)?;
    for id in [&audio_id, &video_id] {
        kit.attach_channel(room, id, AttachChannelOptions::default())
            .await?;
    }
    let (video, session) = join(kit, room, &video_id, &audio_id).await?;
    let input = voice
        .bound_input(&session)
        .ok_or("missing microphone session")?;
    let captured = source
        .capture(&mic, &session, &input, &video, captions.as_deref(), frames)
        .await;
    let left_camera = kit.leave(&video).await;
    let left_mic = kit.leave(&session).await;
    captured.and(left_camera).and(left_mic)
}

async fn join(
    kit: &RoomKit,
    room: &RoomId,
    video_id: &ChannelId,
    audio_id: &ChannelId,
) -> Result<(Arc<VideoSession>, Arc<VoiceSession>), ChannelError> {
    let participant = ParticipantId::new("local")?;
    // Join both tracks before the first block can fix the MP4 header.
    let video = kit
        .join(
            room,
            video_id,
            VideoJoinOptions {
                participant_id: Some(participant.clone()),
                ..Default::default()
            },
        )
        .await?;
    let session = Arc::new(VoiceSession::new(
        "mic".into(),
        room.clone(),
        participant,
        audio_id.clone(),
        VoiceSessionOptions::default(),
    ));
    let session = kit
        .join(
            room,
            audio_id,
            JoinOptions {
                session: Some(session),
                ..Default::default()
            },
        )
        .await?;
    Ok((video, session))
}

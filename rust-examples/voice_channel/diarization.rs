//! Two people speaking into one microphone, attributed in the room timeline.
mod display;
mod local;
#[cfg(feature = "nemotron")]
mod multitalker;
use super::{device, headset_session};
use roomkit::{
    ChannelError, RoomKit, VoiceChannel, VoiceChannelOptions, framework_aware,
    model::ChannelId,
    voice::{AudioChunk, VoiceBackend, VoiceChannelSession},
};
use roomkit_providers_meta::{MetaSttConfig, MetaSttMode, MetaSttProvider};
use std::{env, path::Path, sync::Arc};

pub(super) fn recognizer() -> Result<MetaSttProvider, ChannelError> {
    let mut config = MetaSttConfig::new(
        env::var("META_API_KEY").map_err(|_| "set META_API_KEY to use Meta STT")?,
    );
    config.mode = MetaSttMode::Diarization;
    if let Ok(language) = env::var("LANGUAGE_BIAS") {
        config.language_bias.push(language);
    }
    println!("Meta STT | {} | DIARIZATION", config.model);
    MetaSttProvider::new(config)
}
pub(super) async fn command(args: &[std::ffi::OsString]) -> Result<(), ChannelError> {
    if args.first().is_some_and(|flag| flag == "--multitalker") {
        let [_, wav] = args else {
            return Err("usage: voice_channel --diarization --multitalker INPUT.wav".into());
        };
        #[cfg(feature = "nemotron")]
        return multitalker::transcribe(Path::new(wav)).await;
        #[cfg(not(feature = "nemotron"))]
        return Err(format!(
            "build voice_channel with the nemotron feature to transcribe {}",
            Path::new(wav).display()
        )
        .into());
    }
    let (profile, args) = match args {
        [flag, rest @ ..] if flag == "--profile" => (true, rest),
        _ => (false, args),
    };
    let recording = match args {
        [] => None,
        [path] if !path.as_encoded_bytes().starts_with(b"--") => Some(Path::new(path)),
        _ => return Err("usage: voice_channel --diarization [--profile] [INPUT.wav]".into()),
    };
    run(recording, profile).await
}
async fn run(recording: Option<&Path>, profile: bool) -> Result<(), ChannelError> {
    let kit = RoomKit::new(roomkit::RoomKitOptions::default());
    let mic = ChannelId::new("voice")?;
    let mut options = match env::var("VOICE_DIARIZATION").as_deref() {
        #[cfg(all(feature = "nemotron", feature = "sherpa-onnx"))]
        Ok("parakeet") => local::multitalker(profile)?,
        Ok("nemotron") => local::options(profile)?,
        Err(env::VarError::NotPresent) | Ok("meta") => VoiceChannelOptions {
            stt: Some(Arc::new(recognizer()?)),
            ..Default::default()
        },
        _ => return Err("VOICE_DIARIZATION must be meta, nemotron or parakeet (local modes require nemotron and sherpa-onnx features)".into()),
    };
    let backend = recording
        .is_none()
        .then(|| device::open(false).map(Arc::new))
        .transpose()?;
    crate::capture::configure(
        options.pipeline.get_or_insert_with(Default::default),
        backend.as_ref().is_some_and(|b| b.feeds_aec_reference()),
        false,
    )?;
    let local_vad = options.pipeline.as_ref().is_some_and(|p| p.vad.is_some());
    options.backend = backend.clone().map(|b| -> Arc<dyn VoiceBackend> { b });
    options.enable_barge_in = false;
    let voice = VoiceChannel::new(mic.clone(), options)?;
    kit.register_channel(framework_aware(voice.clone()))?;
    let _display = display::attach(&kit, profile)?;
    let room = kit
        .create_room(roomkit::CreateRoomOptions::default())
        .await?
        .id;
    let binding = kit
        .attach_channel(&room, &mic, roomkit::AttachChannelOptions::default())
        .await?;
    let session = headset_session(&kit, &room, mic).await?;
    let input = voice.bind_session(Arc::clone(&session), &room, binding)?;
    let outcome = if let Some(path) = recording {
        playback(path, &input, local_vad).await
    } else if let Some(backend) = backend {
        backend
            .accept_shared(Arc::clone(&session), Arc::new(()))
            .await?;
        println!(
            "Listening. Take turns speaking into the same microphone. Press Ctrl+C to finish."
        );
        tokio::select! {r=input.wait()=>r,stop=tokio::signal::ctrl_c()=>{stop?;input.finish_input();input.wait().await}}
    } else {
        unreachable!()
    };
    voice.unbind_session(&session);
    kit.close().await?;
    outcome
}
async fn playback(
    path: &Path,
    input: &VoiceChannelSession,
    local_vad: bool,
) -> Result<(), ChannelError> {
    let mut wav = hound::WavReader::open(path)?;
    let spec = wav.spec();
    if spec.channels != 1
        || spec.bits_per_sample != 16
        || spec.sample_format != hound::SampleFormat::Int
    {
        return Err("expected a mono PCM16 WAV".into());
    }
    let mut samples = wav.samples::<i16>();
    let size = usize::try_from(spec.sample_rate / 50)?.max(1);
    loop {
        let mut bytes = Vec::with_capacity(size * 2);
        for sample in (&mut samples).take(size) {
            bytes.extend(sample?.to_le_bytes());
        }
        if bytes.is_empty() {
            break;
        }
        input
            .feed_audio(AudioChunk {
                sample_rate: spec.sample_rate,
                ..AudioChunk::new(bytes.into())
            })
            .await?;
    }
    // A finite WAV may stop on the last voiced sample. Give the local VAD its
    // trailing silence so it can finalize the STT and diarization together.
    if local_vad {
        for _ in 0..50 {
            input
                .feed_audio(AudioChunk {
                    sample_rate: spec.sample_rate,
                    ..AudioChunk::new(vec![0; size * 2].into())
                })
                .await?;
        }
    }
    input.finish_input();
    input.wait().await
}

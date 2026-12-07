//! Two people speaking into one microphone, attributed in the room timeline.
use super::{device, headset_session};
use roomkit::{
    ChannelError, HookExecution, HookOptions, HookTrigger, RoomKit, VoiceChannel,
    VoiceChannelOptions, framework_aware,
    model::{ChannelId, EventContent, RoomContext, RoomEvent},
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
pub(super) async fn run(recording: Option<&Path>) -> Result<(), ChannelError> {
    let kit = RoomKit::new(roomkit::RoomKitOptions::default());
    let mic = ChannelId::new("voice")?;
    let stt = recognizer()?;
    let backend = recording
        .is_none()
        .then(|| device::open(false).map(Arc::new))
        .transpose()?;
    let voice = VoiceChannel::new(
        mic.clone(),
        VoiceChannelOptions {
            stt: Some(Arc::new(stt)),
            backend: backend.clone().map(|b| -> Arc<dyn VoiceBackend> { b }),
            enable_barge_in: false,
            ..Default::default()
        },
    )?;
    kit.register_channel(framework_aware(voice.clone()))?;
    kit.hook(
        HookTrigger::AfterBroadcast,
        |event: RoomEvent, _: RoomContext| async move {
            if let EventContent::Text(text) = event.content {
                let name = event
                    .metadata
                    .get("sender_name")
                    .and_then(|s| s.as_str())
                    .unwrap_or("Unknown speaker");
                println!("{name}: {}", text.body);
            }
        },
        HookOptions {
            execution: HookExecution::Async,
            ..Default::default()
        },
    )?;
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
        playback(path, &input).await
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
async fn playback(path: &Path, input: &VoiceChannelSession) -> Result<(), ChannelError> {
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
    input.finish_input();
    input.wait().await
}

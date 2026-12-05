//! A headset and a single voice assistant in a RoomKit room.
#![expect(
    clippy::print_stdout,
    reason = "tell the caller when the microphone is ready"
)]

mod reminder;

use roomkit::{
    AttachChannelOptions, ChannelError, CreateRoomOptions, RoomKit, RoomKitOptions, VoiceChannel,
    VoiceChannelOptions, framework_aware,
    model::{ChannelId, ParticipantId},
    voice::{VoiceBackend, VoiceSession, VoiceSessionOptions},
};
use roomkit_ai::{AiChannel, AiChannelOptions};
use roomkit_providers_anthropic::{Anthropic, AnthropicConfig};
use roomkit_providers_deepgram::{DeepgramConfig, DeepgramSttProvider};
use roomkit_providers_elevenlabs::{ElevenLabsConfig, ElevenLabsTtsProvider};
use roomkit_providers_local_audio::{LocalAudioBackend, LocalAudioOptions};
use std::{env, sync::Arc};

#[tokio::main]
async fn main() -> Result<(), ChannelError> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    match args.as_slice() {
        [] => run(false).await,
        [flag] if flag == "--reminder" => run(true).await,
        [flag] if flag == "--help" || flag == "-h" => {
            println!(
                "voice_channel [--reminder]\n  --reminder  Deliver a reminder during the first spoken reply, then exit."
            );
            Ok(())
        }
        _ => Err("usage: voice_channel [--reminder]".into()),
    }
}

async fn run(reminder_enabled: bool) -> Result<(), ChannelError> {
    let kit = RoomKit::new(RoomKitOptions::default());
    let mic = ChannelId::new("voice")?;
    let claude = ChannelId::new("claude")?;
    let backend = Arc::new(LocalAudioBackend::new(LocalAudioOptions {
        output_sample_rate: 16_000,
        mute_mic_during_playback: false,
        ..Default::default()
    })?);

    let voice = VoiceChannel::new(
        mic.clone(),
        speech(Arc::<LocalAudioBackend>::clone(&backend))?,
    )?;
    kit.register_channel(framework_aware(voice.clone()))?;
    kit.register_channel(assistant(claude.clone())?)?;

    let room = kit.create_room(CreateRoomOptions::default()).await?.id;
    kit.attach_channel(&room, &claude, AttachChannelOptions::default())
        .await?;
    let binding = kit
        .attach_channel(&room, &mic, AttachChannelOptions::default())
        .await?;
    let session = Arc::new(VoiceSession::new(
        "headset".into(),
        room.clone(),
        ParticipantId::new("caller")?,
        mic,
        VoiceSessionOptions::default(),
    ));
    let input = voice.bind_session(Arc::clone(&session), &room, binding)?;
    let conversation = async {
        backend
            .accept_shared(Arc::clone(&session), Arc::new(()))
            .await?;
        println!("Listening. Speak into your headset. Press Ctrl+C to quit.");
        tokio::select! {
            result = reminder::on_first_reply(&kit, &backend, &session, &claude), if reminder_enabled => result,
            ended = input.wait() => ended,
            stopped = tokio::signal::ctrl_c() => Ok(stopped?),
        }
    }
    .await;
    let closed = kit.close().await;
    conversation.and(closed.map_err(Into::into))
}

fn speech(backend: Arc<dyn VoiceBackend>) -> Result<VoiceChannelOptions, ChannelError> {
    let mut stt = DeepgramConfig::new(env::var("DEEPGRAM_API_KEY")?);
    stt.language = env::var("STT_LANGUAGE").unwrap_or_else(|_| "fr".into());
    let mut tts = ElevenLabsConfig::new(env::var("ELEVENLABS_API_KEY")?);
    tts.stream_input = true;
    tts.output_format = "pcm_16000".into();
    Ok(VoiceChannelOptions {
        stt: Some(Arc::new(DeepgramSttProvider::new(stt)?)),
        tts: Some(Arc::new(ElevenLabsTtsProvider::new(tts)?)),
        backend: Some(backend),
        ..Default::default()
    })
}

fn assistant(id: ChannelId) -> Result<AiChannel<Anthropic>, ChannelError> {
    let model = Anthropic::new(AnthropicConfig::new(
        env::var("ANTHROPIC_API_KEY")?,
        "claude-haiku-5-5",
    ))?;
    Ok(AiChannel::new(
        id,
        model,
        AiChannelOptions {
            reasoning_effort: Some("low".into()),
            system_prompt: Some("Reply briefly in the caller's language.".into()),
            ..Default::default()
        },
    )?)
}

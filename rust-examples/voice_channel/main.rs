//! A headset and a single voice assistant in a RoomKit room.
#![expect(
    clippy::print_stdout,
    reason = "tell the caller when the microphone is ready"
)]

#[path = "../shared/voice_deepgram.rs"]
mod deepgram;
#[path = "../shared/voice_device.rs"]
mod device;
mod diagnostics;
mod profile;
mod reminder;

use roomkit::{
    AttachChannelOptions, ChannelError, CreateRoomOptions, RoomKit, RoomKitOptions, VoiceChannel,
    VoiceChannelOptions, framework_aware,
    model::{ChannelId, ParticipantId},
    voice::{VoiceBackend, VoiceChannelSession, VoiceSession, VoiceSessionOptions},
};
use roomkit_ai::{AiChannel, AiChannelOptions};
use roomkit_providers_anthropic::{Anthropic, AnthropicConfig};
use roomkit_providers_elevenlabs::{ElevenLabsConfig, ElevenLabsTtsProvider};
use roomkit_providers_local_audio::LocalAudioBackend;
use std::{env, sync::Arc};

#[tokio::main]
async fn main() -> Result<(), ChannelError> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    match args.as_slice() {
        [] => run(false, false).await,
        [flag] if flag == "--profile" => run(false, true).await,
        [flag] if flag == "--reminder" => run(true, false).await,
        [flag] if flag == "--help" || flag == "-h" => {
            println!(
                "voice_channel [--reminder | --profile]\n  VOICE_GREETING  Words spoken on connection.\n  --profile       Time the first and subsequent spoken turns.\n  --reminder      Deliver a reminder after the first spoken reply. Press Ctrl+C to quit."
            );
            Ok(())
        }
        _ => Err("usage: voice_channel [--reminder | --profile]".into()),
    }
}

async fn run(reminder_enabled: bool, profiling: bool) -> Result<(), ChannelError> {
    let kit = RoomKit::new(RoomKitOptions::default());
    let mic = ChannelId::new("voice")?;
    let claude = ChannelId::new("claude")?;
    let backend = Arc::new(device::open(false)?);
    if reminder_enabled {
        diagnostics::observe(&kit, &backend)?;
    }
    let profile = profiling
        .then(|| profile::Profile::install(&kit, &backend))
        .transpose()?;
    let voice = VoiceChannel::new(
        mic.clone(),
        speech(Arc::<LocalAudioBackend>::clone(&backend), profile.as_ref())?,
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
    let reminder = reminder_enabled
        .then(|| Box::pin(reminder::on_first_reply(&kit, &backend, &session, &claude)));
    let conversation = listen(&voice, &backend, &session, &input, reminder).await;
    let closed = kit.close().await;
    conversation.and(closed.map_err(Into::into))
}

async fn listen(
    voice: &VoiceChannel,
    backend: &LocalAudioBackend,
    session: &Arc<VoiceSession>,
    input: &VoiceChannelSession,
    reminder: Option<impl Future<Output = Result<(), ChannelError>>>,
) -> Result<(), ChannelError> {
    backend
        .accept_shared(Arc::clone(session), Arc::new(()))
        .await?;
    let aec = if backend.feeds_aec_reference() {
        "WebRTC"
    } else {
        "off"
    };
    let greeting = env::var("VOICE_GREETING").unwrap_or_else(|_| "Hello, I'm listening.".into());
    let listening = async {
        tokio::select! {
            ended = input.wait() => {
                ended?;
                Err("local voice input disconnected".into())
            }
            stopped = tokio::signal::ctrl_c() => Ok(stopped?),
        }
    };
    let greet_and_remind = async {
        voice.say(session, &greeting, None).await?;
        println!("Listening (AEC: {aec}). Press Ctrl+C to quit.");
        if let Some(deliver) = reminder {
            deliver.await?;
        }
        Ok(())
    };
    reminder::while_listening(listening, greet_and_remind).await
}

fn speech(
    backend: Arc<dyn VoiceBackend>,
    profile: Option<&profile::Profile>,
) -> Result<VoiceChannelOptions, ChannelError> {
    let mut tts = ElevenLabsConfig::new(env::var("ELEVENLABS_API_KEY")?);
    tts.stream_input = true;
    tts.output_format = "pcm_16000".into();
    Ok(VoiceChannelOptions {
        stt: Some(Arc::new(deepgram::open()?)),
        tts: Some(profile::Profile::speech(
            profile,
            ElevenLabsTtsProvider::new(tts)?,
        )),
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

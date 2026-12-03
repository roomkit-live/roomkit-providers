//! Talk through the system microphone and speaker until the call ends.
use roomkit::{
    ChannelError,
    model::ParticipantId,
    voice::{AudioCaptureSource, CaptureOptions, VoiceSession, VoiceSessionState},
};
use roomkit_providers_local_audio::{
    AudioDevice, LocalAudioBackend, LocalAudioOptions, LocalMicSource,
};
use roomkit_providers_openai::live::OpenAiLiveConfig;
use roomkit_realtime::{RealtimeVoiceChannelOptions, StartSessionOptions};
use std::{env, sync::Arc, time::Duration};

fn headset_options() -> Result<LocalAudioOptions, ChannelError> {
    let mute = match env::var("MUTE_MIC").as_deref() {
        Ok("1" | "true") => true,
        Ok("0" | "false") | Err(env::VarError::NotPresent) => false,
        _ => return Err("MUTE_MIC must be 1 or 0".into()),
    };
    Ok(LocalAudioOptions {
        input_sample_rate: 24_000,
        input_device: env::var("AUDIO_INPUT_DEVICE").ok().map(AudioDevice::Name),
        output_device: env::var("AUDIO_OUTPUT_DEVICE").ok().map(AudioDevice::Name),
        mute_mic_during_playback: mute,
        ..Default::default()
    })
}
async fn headset(replay: bool) -> Result<(LocalAudioBackend, StartSessionOptions), ChannelError> {
    let options = headset_options()?;
    let mut start = StartSessionOptions::default();
    if !replay {
        return Ok((LocalAudioBackend::new(options)?, start));
    }
    let rate = env::var("AUDIO_INPUT_RATE").map_or(Ok(48_000), |value| value.parse::<u32>())?;
    let mic = Arc::new(LocalMicSource::new(
        CaptureOptions {
            sample_rate: rate,
            ..CaptureOptions::default()
        },
        options.input_device.clone(),
    )?);
    mic.start()?;
    let mark = mic.mark();
    println!("Speak now. The session will open in three seconds and replay your phrase.");
    tokio::time::sleep(Duration::from_secs(3)).await;
    start
        .metadata
        .insert("capture_since".into(), serde_json::to_value(mark)?);
    Ok((LocalAudioBackend::with_capture_source(options, mic)?, start))
}
fn channel_options(mode: &str) -> Result<RealtimeVoiceChannelOptions, ChannelError> {
    let default_prompt =
        "Speak briefly in the user's language. Let the user finish speaking before responding.";
    let mut options = RealtimeVoiceChannelOptions {
        input_sample_rate: 24_000,
        output_sample_rate: 24_000,
        voice: Some(env::var("OPENAI_LIVE_VOICE").unwrap_or_else(|_| "marin".to_owned())),
        system_prompt: Some(
            env::var("SYSTEM_PROMPT").unwrap_or_else(|_| default_prompt.to_owned()),
        ),
        ..Default::default()
    };
    if mode == "--local-orders" {
        super::orders::configure(&mut options)?;
    }
    Ok(options)
}
fn ready(mode: &str) -> &'static str {
    match mode {
        "--local-orders" => {
            "Ask about an order, then say 1042 or 0073 when asked. Press Ctrl-C to hang up."
        }
        "--local-mock" | "--local-replay-mock" => {
            "Offline microphone echo ready. Speak into the microphone. Press Ctrl-C to hang up."
        }
        _ => "GPT-Live is ready. Speak into the microphone. Press Ctrl-C to hang up.",
    }
}
pub(super) async fn run(config: OpenAiLiveConfig, mode: &str) -> Result<(), ChannelError> {
    let options = channel_options(mode)?;
    let (backend, start_options) = headset(mode.starts_with("--local-replay")).await?;
    let (kit, channel, room) = super::call::room(config, Arc::new(backend), options).await?;
    let start = channel
        .start_session(
            room,
            ParticipantId::new("local-user")?,
            Arc::new(()),
            start_options,
        )
        .await;
    let call = match start {
        Ok(session) => {
            println!("{}", ready(mode));
            let result = tokio::select! {
                result=tokio::signal::ctrl_c()=>result.map_err(Into::into),
                ()=disconnected(&session)=>Err("the voice session disconnected".into()),
            };
            channel.end_session(&session).await;
            result
        }
        Err(error) => Err(error),
    };
    channel.close().await;
    kit.close().await?;
    call
}
async fn disconnected(session: &VoiceSession) {
    while session.state() != VoiceSessionState::Ended {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

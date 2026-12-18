//! Talk through the system microphone and speaker until the call ends.
use super::call::ProviderConfig;
use roomkit::{
    ChannelError,
    model::ParticipantId,
    voice::{AudioCaptureSource, CaptureOptions},
};
use roomkit_providers_local_audio::{LocalAudioBackend, LocalMicSource};
use roomkit_realtime::StartSessionOptions;
use std::{env, sync::Arc, time::Duration};

async fn headset(replay: bool) -> Result<(LocalAudioBackend, StartSessionOptions), ChannelError> {
    let options = super::headset::audio_options()?;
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
fn ready(mode: &str) -> &'static str {
    match mode {
        "--local-mock" | "--local-replay-mock" => {
            "Offline microphone echo ready. Speak into the microphone. Press Ctrl-C to hang up."
        }
        "--local-meta" => {
            "Muse Realtime Voice is ready. Speak into the microphone. Press Ctrl-C to hang up."
        }
        "--local-gemini" => {
            "Gemini Live is ready. Speak into the microphone. Press Ctrl-C to hang up."
        }
        _ => "GPT-Live is ready. Speak into the microphone. Press Ctrl-C to hang up.",
    }
}
pub(super) async fn run(config: ProviderConfig, mode: &str) -> Result<(), ChannelError> {
    let mut options = super::headset::voice_options();
    if matches!(config, ProviderConfig::Gemini(_)) {
        options.voice = env::var("GEMINI_LIVE_VOICE").ok();
    }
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
            let result = super::headset::wait_for_hangup(&session).await;
            channel.end_session(&session).await;
            result
        }
        Err(error) => Err(error),
    };
    channel.close().await;
    kit.close().await?;
    call
}

//! Device selection, voice preferences and call termination for the local headset.
use roomkit::{
    ChannelError,
    voice::{VoiceSession, VoiceSessionState},
};
use roomkit_providers_local_audio::{AudioDevice, LocalAudioOptions};
use roomkit_realtime::RealtimeVoiceChannelOptions;
use std::{env, time::Duration};

pub(super) fn audio_options() -> Result<LocalAudioOptions, ChannelError> {
    let mute = match env::var("MUTE_MIC").as_deref() {
        Ok("1" | "true") => true,
        Ok("0" | "false") | Err(env::VarError::NotPresent) => false,
        _ => return Err("MUTE_MIC must be 1 or 0".into()),
    };
    Ok(LocalAudioOptions {
        aec: echo_canceller()?,
        input_sample_rate: 24_000,
        input_device: env::var("AUDIO_INPUT_DEVICE").ok().map(AudioDevice::Name),
        output_device: env::var("AUDIO_OUTPUT_DEVICE").ok().map(AudioDevice::Name),
        mute_mic_during_playback: mute,
        ..Default::default()
    })
}

fn echo_canceller() -> Result<Option<std::sync::Arc<dyn roomkit::voice::AecProvider>>, ChannelError>
{
    match env::var("AEC").as_deref() {
        Ok("0") => Ok(None),
        #[cfg(feature = "webrtc-aec")]
        Ok("webrtc") | Err(env::VarError::NotPresent) => {
            let delay = env::var("AEC_DELAY_MS")
                .ok()
                .map(|s| s.parse::<u16>())
                .transpose()?;
            if delay.is_some_and(|d| d > 500) {
                return Err("AEC_DELAY_MS must be between 0 and 500".into());
            }
            Ok(Some(std::sync::Arc::new(
                roomkit_providers_local_audio::WebRtcAecProvider::new(delay.filter(|d| *d != 0)),
            )))
        }
        #[cfg(not(feature = "webrtc-aec"))]
        Err(env::VarError::NotPresent) => Ok(None),
        #[cfg(not(feature = "webrtc-aec"))]
        Ok("webrtc") => Err("build the example with --features webrtc-aec".into()),
        _ => Err("AEC must be webrtc or 0".into()),
    }
}

pub(super) fn voice_options() -> RealtimeVoiceChannelOptions {
    let default_prompt =
        "Speak briefly in the user's language. Let the user finish speaking before responding.";
    RealtimeVoiceChannelOptions {
        input_sample_rate: 24_000,
        output_sample_rate: 24_000,
        voice: Some(env::var("OPENAI_LIVE_VOICE").unwrap_or_else(|_| "marin".to_owned())),
        system_prompt: Some(
            env::var("SYSTEM_PROMPT").unwrap_or_else(|_| default_prompt.to_owned()),
        ),
        ..Default::default()
    }
}

pub(super) async fn wait_for_hangup(session: &VoiceSession) -> Result<(), ChannelError> {
    tokio::select! {
        result = tokio::signal::ctrl_c() => Ok(result?),
        () = disconnected(session) => Err("the voice session disconnected".into()),
    }
}

pub(super) async fn disconnected(session: &VoiceSession) {
    while session.state() != VoiceSessionState::Ended {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

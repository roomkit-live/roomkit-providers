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
        input_sample_rate: 24_000,
        input_device: env::var("AUDIO_INPUT_DEVICE").ok().map(AudioDevice::Name),
        output_device: env::var("AUDIO_OUTPUT_DEVICE").ok().map(AudioDevice::Name),
        mute_mic_during_playback: mute,
        ..Default::default()
    })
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

async fn disconnected(session: &VoiceSession) {
    while session.state() != VoiceSessionState::Ended {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

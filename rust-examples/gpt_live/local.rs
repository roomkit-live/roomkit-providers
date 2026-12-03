//! Talk through the system microphone and speaker until the call ends.
use roomkit::{
    ChannelError,
    model::ParticipantId,
    voice::{VoiceSession, VoiceSessionState},
};
use roomkit_providers_local_audio::{AudioDevice, LocalAudioBackend, LocalAudioOptions};
use roomkit_providers_openai::live::OpenAiLiveConfig;
use roomkit_realtime::{RealtimeVoiceChannelOptions, StartSessionOptions};
use std::{env, sync::Arc, time::Duration};

fn headset() -> Result<LocalAudioBackend, ChannelError> {
    let mute = match env::var("MUTE_MIC").as_deref() {
        Ok("1" | "true") => true,
        Ok("0" | "false") | Err(env::VarError::NotPresent) => false,
        _ => return Err("MUTE_MIC must be 1 or 0".into()),
    };
    LocalAudioBackend::new(LocalAudioOptions {
        input_sample_rate: 24_000,
        input_device: env::var("AUDIO_INPUT_DEVICE").ok().map(AudioDevice::Name),
        output_device: env::var("AUDIO_OUTPUT_DEVICE").ok().map(AudioDevice::Name),
        mute_mic_during_playback: mute,
        ..Default::default()
    })
}
pub(super) async fn run(config: OpenAiLiveConfig, offline: bool) -> Result<(), ChannelError> {
    let options=RealtimeVoiceChannelOptions {
        input_sample_rate:24_000, output_sample_rate:24_000,
        voice:Some(env::var("OPENAI_LIVE_VOICE").unwrap_or_else(|_|"marin".to_owned())),
        system_prompt:Some(env::var("SYSTEM_PROMPT").unwrap_or_else(|_|"Speak briefly in the user's language. Let the user finish speaking before responding.".to_owned())),
        ..Default::default()
    };
    let (kit, channel, room) = super::call::room(config, Arc::new(headset()?), options).await?;
    let start = channel
        .start_session(
            room,
            ParticipantId::new("local-user")?,
            Arc::new(()),
            StartSessionOptions::default(),
        )
        .await;
    let call = match start {
        Ok(session) => {
            if offline {
                println!(
                    "Offline microphone echo ready. Speak into the microphone. Press Ctrl-C to hang up."
                );
            } else {
                println!("GPT-Live is ready. Speak into the microphone. Press Ctrl-C to hang up.");
            }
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

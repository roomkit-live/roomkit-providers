//! Choose the local transport and configure its echo canceller.
use roomkit::{
    ChannelError,
    voice::{CaptureOptions, MockCaptureSource},
};
use roomkit_providers_local_audio::{AudioDevice, LocalAudioBackend, LocalAudioOptions};
use std::{env, sync::Arc};

pub(super) fn open(recording: bool) -> Result<LocalAudioBackend, ChannelError> {
    if recording {
        LocalAudioBackend::with_capture_source(
            options()?,
            Arc::new(MockCaptureSource::new(CaptureOptions::default())?),
        )
    } else {
        LocalAudioBackend::new(options()?)
    }
}

fn options() -> Result<LocalAudioOptions, ChannelError> {
    let aec: Option<Arc<dyn roomkit::voice::AecProvider>> = match env::var("AEC").as_deref() {
        Ok("0") => None,
        #[cfg(feature = "webrtc-aec")]
        Ok("webrtc") | Err(env::VarError::NotPresent) => Some(Arc::new(
            roomkit_providers_local_audio::WebRtcAecProvider::for_speech_recognition(None),
        )),
        #[cfg(not(feature = "webrtc-aec"))]
        Err(env::VarError::NotPresent) => None,
        _ => return Err("use AEC=0 for headphones or build with --features webrtc-aec".into()),
    };
    Ok(LocalAudioOptions {
        aec,
        input_sample_rate: input_rate()?,
        output_sample_rate: 16_000,
        input_device: input_device(),
        output_device: env::var("AUDIO_OUTPUT_DEVICE").ok().map(AudioDevice::Name),
        mute_mic_during_playback: false,
        ..LocalAudioOptions::default()
    })
}

pub(super) fn input_device() -> Option<AudioDevice> {
    env::var("AUDIO_INPUT_DEVICE").ok().map(AudioDevice::Name)
}

pub(super) fn input_rate() -> Result<u32, ChannelError> {
    Ok(env::var("AUDIO_INPUT_RATE").map_or(Ok(16_000), |v| v.parse())?)
}

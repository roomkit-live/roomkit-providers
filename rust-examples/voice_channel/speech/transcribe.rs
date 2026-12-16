//! Keep model selection local to this example.
use roomkit::{ChannelError, voice::SttProvider};
use std::sync::Arc;

#[cfg(feature = "transcribe-cpp")]
pub(super) fn recognizer() -> Result<Arc<dyn SttProvider>, ChannelError> {
    use roomkit_providers_transcribe_cpp::{TranscribeCppSttOptions, TranscribeCppSttProvider};
    use std::env;

    let path = env::var_os("STT_MODEL").ok_or("set STT_MODEL to a local Cohere GGUF")?;
    let mut options = TranscribeCppSttOptions::default();
    if let Ok(language) = env::var("STT_LANGUAGE") {
        options.language = language;
    }
    if let Ok(backend) = env::var("STT_BACKEND") {
        options.backend = backend;
    }
    if let Ok(mode) = env::var("STT_TRANSCRIPT_MODE") {
        options.transcript_mode = mode;
    }
    Ok(Arc::new(TranscribeCppSttProvider::new(
        path.into(),
        &options,
    )?))
}

#[cfg(not(feature = "transcribe-cpp"))]
pub(super) fn recognizer() -> Result<Arc<dyn SttProvider>, ChannelError> {
    Err("build voice_channel with --features local-audio,transcribe-cpp for this recognizer".into())
}

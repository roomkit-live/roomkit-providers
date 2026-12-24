//! Gemini recording recognition and serialization of its timed output.
use crate::{
    errors::Failure,
    stt::{
        Builder, RecognitionFailure, SttVendor,
        recording::{Recognizer, RecordingBuilder, Source},
    },
};
use roomkit::voice::VoiceFuture;
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_providers_gemini::stt::{
    GeminiSTTConfig, GeminiSTTError, GeminiSTTProvider, Recording,
};
use std::sync::Arc;

pub(super) struct Batch;
impl SttVendor for Batch {
    const NAME: &'static str = "gemini_recording";
    const LABEL: &'static str = "GeminiSTT";
    const BUILD: Option<Builder> = Some(|settings, key| Ok(build(settings, key)?));
    const RECORDING: Option<RecordingBuilder> = Some(|settings, key| Ok(build(settings, key)?));

    fn failure(e: &roomkit::ChannelError) -> Failure {
        failure(e, Self::LABEL)
    }
}

fn build(config: &str, key: Option<String>) -> Result<Arc<GeminiSTTProvider>, String> {
    let mut cfg: GeminiSTTConfig =
        serde_json::from_str(config).map_err(|_| "invalid Gemini recording settings")?;
    cfg.api_key = key.unwrap_or_default();
    GeminiSTTProvider::new(cfg)
        .map(Arc::new)
        .map_err(|e| e.to_string())
}

impl Recognizer for GeminiSTTProvider {
    fn recognize(&self, source: Source) -> VoiceFuture<'_, String> {
        Box::pin(async move {
            let source = match source {
                Source::Path(path) => Recording::Path(path),
                Source::Audio(audio) => Recording::Audio(audio),
            };
            let transcript = self.transcribe_recording(source).await?;
            Ok(serde_json::to_string(&transcript)?)
        })
    }
}

pub(super) fn failure(e: &roomkit::ChannelError, label: &str) -> Failure {
    let service = e.downcast_ref::<GeminiSTTError>();
    if let Some(input) = service.filter(|e| e.invalid) {
        return RecognitionFailure::invalid_input(input);
    }
    let error = ProviderError::new(
        service.map_or_else(|| "Gemini transcription failed".into(), ToString::to_string),
        ProviderErrorOptions {
            provider: label.into(),
            status_code: service.and_then(|e| e.status),
            retryable: service.is_some_and(|e| e.retryable),
            ..Default::default()
        },
    );
    RecognitionFailure::translate(error, None, None)
}

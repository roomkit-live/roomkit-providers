//! Voxtral file and realtime recognition share one native configuration.
use crate::errors::Failure;
use crate::stt::{Builder, RecognitionFailure, SttVendor};
use roomkit::voice::SttProvider;
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_providers_client::realtime::UpgradeRefusal;
use roomkit_providers_mistral::{VoxtralSTTConfig, VoxtralSTTError, VoxtralSTTProvider};
use std::sync::Arc;

pub(super) struct Voxtral;

impl SttVendor for Voxtral {
    const NAME: &'static str = "voxtral";
    const LABEL: &'static str = "VoxtralSTT";
    const BUILD: Option<Builder> = Some(build);
    const INLINE_AUDIO: bool = true;
    const REMOTE_AUDIO: bool = true;
    fn failure(error: &roomkit::ChannelError) -> Failure {
        let service = error.downcast_ref::<VoxtralSTTError>();
        let status_code = service.and_then(|e| e.status_code).or_else(|| {
            error
                .downcast_ref::<UpgradeRefusal>()
                .map(|e| e.status.as_u16())
        });
        let retryable = service.is_some_and(|e| e.retryable)
            || matches!(status_code, Some(408 | 429 | 500..=599))
            || error.is::<std::io::Error>()
            || error.is::<tokio::time::error::Elapsed>()
            || error
                .downcast_ref::<reqwest::Error>()
                .is_some_and(|e| e.is_connect() || e.is_timeout() || e.is_body());
        let failure = ProviderError::new(
            "Voxtral STT could not complete the transcription",
            ProviderErrorOptions {
                provider: Self::LABEL.to_owned(),
                status_code,
                retryable,
                ..Default::default()
            },
        );
        RecognitionFailure::translate(
            failure,
            service.and_then(|e| e.code.clone()),
            service.and_then(|e| e.error_type.clone()),
        )
    }
}

fn build(config: &str, key: Option<String>) -> Result<Arc<dyn SttProvider>, String> {
    let cfg: VoxtralSTTConfig =
        serde_json::from_str(config).map_err(|_| "invalid Voxtral STT settings")?;
    let provider = VoxtralSTTProvider::new(cfg.with_api_key(key.unwrap_or_default()))
        .map_err(|e| e.to_string())?;
    Ok(Arc::new(provider))
}

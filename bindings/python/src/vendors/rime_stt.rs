//! Rime recognition over the shared STT binding.
use crate::errors::Failure;
use crate::stt::{Builder, RecognitionFailure, SttVendor};
use roomkit::voice::SttProvider;
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_providers_client::realtime::UpgradeRefusal;
use roomkit_providers_rime::{RimeInputError, RimeSTTConfig, RimeSTTError, RimeSTTProvider};
use std::sync::Arc;

pub(super) struct Rime;
impl SttVendor for Rime {
    const NAME: &'static str = "rime";
    const LABEL: &'static str = "RimeSTT";
    const BUILD: Option<Builder> = Some(build);
    const INLINE_AUDIO: bool = true;
    // An interrupted microphone does not complete a Rime utterance.
    const FLUSH_ON_INPUT_ERROR: bool = false;
    const LANGUAGES: &'static [&'static str] = RimeSTTConfig::LANGUAGES;

    fn failure(error: &roomkit::ChannelError) -> Failure {
        if let Some(invalid) = error.downcast_ref::<RimeInputError>() {
            return RecognitionFailure::invalid_input(invalid);
        }
        let service = error.downcast_ref::<RimeSTTError>();
        let status_code = error
            .downcast_ref::<UpgradeRefusal>()
            .map(|e| e.status.as_u16());
        let timeout = error.is::<tokio::time::error::Elapsed>();
        let retryable = service.is_some_and(RimeSTTError::retryable)
            || timeout
            || matches!(status_code, Some(408 | 429 | 500..=599));
        let failure = ProviderError::new(
            "Rime STT could not complete the transcription",
            ProviderErrorOptions {
                provider: Self::LABEL.to_owned(),
                status_code,
                retryable,
                ..Default::default()
            },
        );
        RecognitionFailure::with_request_id(
            failure,
            None,
            service
                .map(|e| e.kind)
                .or(timeout.then_some("timeout"))
                .map(str::to_owned),
            service.and_then(|e| e.request_id.clone()),
        )
    }
}
fn build(config: &str, key: Option<String>) -> Result<Arc<dyn SttProvider>, String> {
    let mut cfg: RimeSTTConfig =
        serde_json::from_str(config).map_err(|_| "invalid Rime STT settings")?;
    cfg.api_key = key.unwrap_or_default();
    let provider = RimeSTTProvider::new(cfg).map_err(|e| e.to_string())?;
    Ok(Arc::new(provider))
}

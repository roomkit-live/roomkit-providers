//! Gradium recognition uses one WebSocket for successive turns.
use crate::errors::Failure;
use crate::stt::{Builder, RecognitionFailure, SttVendor};
use roomkit::voice::SttProvider;
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_providers_client::realtime::UpgradeRefusal;
use roomkit_providers_gradium::{GradiumInputError, GradiumSttConfig, GradiumSttProvider};
use std::sync::Arc;

pub(super) struct Gradium;

impl SttVendor for Gradium {
    const NAME: &'static str = "gradium";
    const LABEL: &'static str = "GradiumSTT";
    const BUILD: Option<Builder> = Some(build);

    fn failure(error: &roomkit::ChannelError) -> Failure {
        if let Some(input) = error.downcast_ref::<GradiumInputError>() {
            return RecognitionFailure::invalid_input(input);
        }
        let status_code = error
            .downcast_ref::<UpgradeRefusal>()
            .map(|e| e.status.as_u16());
        let retryable = matches!(status_code, Some(408 | 429 | 500..=599))
            || error.is::<std::io::Error>()
            || error.is::<tokio::time::error::Elapsed>();
        // Keep free-form service messages, credentials and speech hints out of exceptions.
        let failure = ProviderError::new(
            "Gradium STT could not complete the transcription",
            ProviderErrorOptions {
                provider: Self::LABEL.to_owned(),
                status_code,
                retryable,
                ..Default::default()
            },
        );
        RecognitionFailure::translate(failure, None, None)
    }
}

fn build(config: &str, key: Option<String>) -> Result<Arc<dyn SttProvider>, String> {
    #[cfg(feature = "testing")]
    let (settings, peer) = crate::stt::test_settings(config)?;
    #[cfg(feature = "testing")]
    let config = settings.as_str();
    let mut cfg: GradiumSttConfig =
        serde_json::from_str(config).map_err(|_| "invalid Gradium STT settings")?;
    cfg.api_key = key.unwrap_or_default();
    let provider = GradiumSttProvider::new(cfg).map_err(|e| e.to_string())?;
    #[cfg(feature = "testing")]
    if let Some(peer) = peer {
        let mut provider = provider;
        provider.point_at(peer).map_err(|e| e.to_string())?;
        return Ok(Arc::new(provider));
    }
    Ok(Arc::new(provider))
}

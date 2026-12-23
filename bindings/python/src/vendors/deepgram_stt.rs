//! Nova and Flux share the same native recognizer.
use crate::errors::Failure;
use crate::stt::{Builder, RecognitionFailure, SttVendor};
use roomkit::voice::SttProvider;
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_providers_client::realtime::UpgradeRefusal;
use roomkit_providers_deepgram::{DeepgramConfig, DeepgramInputError, DeepgramSttProvider};
use std::sync::Arc;

pub(super) struct Deepgram;

impl SttVendor for Deepgram {
    const NAME: &'static str = "deepgram";
    const LABEL: &'static str = "DeepgramSTT";
    const BUILD: Option<Builder> = Some(build);
    const REMOTE_AUDIO: bool = true;

    fn failure(error: &roomkit::ChannelError) -> Failure {
        if let Some(input) = error.downcast_ref::<DeepgramInputError>() {
            return RecognitionFailure::invalid_input(input);
        }
        let http = error.downcast_ref::<reqwest::Error>();
        let status_code = http
            .and_then(reqwest::Error::status)
            .or_else(|| error.downcast_ref::<UpgradeRefusal>().map(|e| e.status))
            .map(|status| status.as_u16());
        let retryable = matches!(status_code, Some(408 | 429 | 500..=599))
            || http.is_some_and(|e| e.is_connect() || e.is_timeout())
            || error.is::<std::io::Error>()
            || error.is::<tokio::time::error::Elapsed>();
        // HTTP query strings and service messages can include the caller's speech hints.
        let failure = ProviderError::new(
            "Deepgram STT could not complete the transcription",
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
    let (settings, peer) = test_settings(config)?;
    #[cfg(feature = "testing")]
    let config = settings.as_str();
    let mut cfg: DeepgramConfig =
        serde_json::from_str(config).map_err(|_| "invalid Deepgram STT settings")?;
    cfg.api_key = key
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic()))
        .ok_or("invalid Deepgram API key")?;
    if cfg.model.starts_with("flux-") && !cfg.is_flux() {
        return Err("unsupported Deepgram Flux model".into());
    }
    let provider = DeepgramSttProvider::new(cfg).map_err(|e| e.to_string())?;
    #[cfg(feature = "testing")]
    if let Some(peer) = peer {
        let mut provider = provider;
        provider.point_at(peer).map_err(|e| e.to_string())?;
        return Ok(Arc::new(provider));
    }
    Ok(Arc::new(provider))
}

#[cfg(feature = "testing")]
fn test_settings(config: &str) -> Result<(String, Option<std::net::SocketAddr>), String> {
    let mut settings: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(config).map_err(|_| "invalid Deepgram STT settings")?;
    let peer = settings
        .remove("test_peer")
        .map(serde_json::from_value)
        .transpose()
        .map_err(|_| "invalid test address")?;
    Ok((serde_json::Value::Object(settings).to_string(), peer))
}

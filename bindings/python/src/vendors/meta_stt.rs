//! Build hosted recognition on the shared speech bridge.
use crate::errors::Failure;
use crate::stt::{Builder, RecognitionFailure, SttVendor};
use roomkit::voice::SttProvider;
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_providers_meta::{MetaSttConfig, MetaSttError, MetaSttProvider};
use std::sync::Arc;

pub(super) struct Meta;

impl SttVendor for Meta {
    const NAME: &'static str = "meta";
    const LABEL: &'static str = "MetaSTT";
    const BUILD: Option<Builder> = Some(build);
    const INLINE_AUDIO: bool = true;
    const LANGUAGES: &'static [&'static str] = roomkit_providers_meta::SUPPORTED_LANGUAGES;

    fn failure(error: &roomkit::ChannelError) -> Failure {
        service_error(error)
    }
}

fn build(config: &str, key: Option<String>) -> Result<Arc<dyn SttProvider>, String> {
    let mut settings: MetaSttConfig =
        serde_json::from_str(config).map_err(|_| "invalid Meta STT configuration")?;
    settings.api_key = key.unwrap_or_default();
    Ok(Arc::new(
        MetaSttProvider::new(settings).map_err(|e| e.to_string())?,
    ))
}

/// Pass service metadata through the same error path for HTTP and WebSocket.
fn service_error(error: &roomkit::ChannelError) -> Failure {
    let options = ProviderErrorOptions {
        provider: Meta::LABEL.to_owned(),
        ..Default::default()
    };
    let Some(cause) = MetaSttError::from_channel(error) else {
        // Keep transport URLs and untrusted response bodies out of the error.
        let retryable = error.is::<std::io::Error>()
            || error.is::<tokio::time::error::Elapsed>()
            || error
                .downcast_ref::<reqwest::Error>()
                .is_some_and(|e| e.is_timeout() || e.is_connect());
        let error = ProviderError::new(
            "Meta STT could not complete the transcription",
            ProviderErrorOptions {
                retryable,
                ..options
            },
        );
        return RecognitionFailure::translate(error, None, None);
    };
    let options = ProviderErrorOptions {
        retryable: cause.retryable,
        status_code: cause.status_code,
        ..options
    };
    RecognitionFailure::translate(
        ProviderError::new(cause.to_string(), options),
        cause.code.clone(),
        cause.error_type.clone(),
    )
}

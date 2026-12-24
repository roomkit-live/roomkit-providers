//! Azure MAI streaming recognition over the shared STT binding.
use crate::errors::Failure;
use crate::stt::{Builder, RecognitionFailure, SttVendor};
use roomkit::voice::SttProvider;
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_providers_azure::{
    AzureMAIInputError, AzureMAISTTConfig, AzureMAISTTError, AzureMAISTTProvider,
};
use std::sync::Arc;

pub(super) struct AzureMai;

impl SttVendor for AzureMai {
    const NAME: &'static str = "azure_mai";
    const LABEL: &'static str = "AzureMAISTT";
    const BUILD: Option<Builder> = Some(build);
    const LANGUAGES: &'static [&'static str] = AzureMAISTTConfig::LANGUAGES;

    fn failure(error: &roomkit::ChannelError) -> Failure {
        if let Some(invalid) = error.downcast_ref::<AzureMAIInputError>() {
            return RecognitionFailure::invalid_input(invalid);
        }
        let service = error.downcast_ref::<AzureMAISTTError>();
        let message =
            service.map_or_else(|| "MAI-Transcribe failed".to_owned(), ToString::to_string);
        let failure = ProviderError::new(
            message,
            ProviderErrorOptions {
                provider: Self::LABEL.to_owned(),
                status_code: service.and_then(|e| e.status_code),
                retryable: service.is_some_and(|e| e.retryable),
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
    let mut cfg: AzureMAISTTConfig =
        serde_json::from_str(config).map_err(|_| "invalid MAI-Transcribe settings")?;
    cfg.api_key = key.unwrap_or_default();
    let provider = AzureMAISTTProvider::new(cfg).map_err(|e| e.to_string())?;
    Ok(Arc::new(provider))
}

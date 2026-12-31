//! Qwen Audio recognition over the shared STT binding.
use crate::errors::Failure;
use crate::stt::{Builder, RecognitionFailure, SttVendor};
use roomkit::voice::SttProvider;
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_providers_client::realtime::UpgradeRefusal;
use roomkit_providers_qwen::{
    QwenAudioError, QwenAudioInputError, QwenAudioSTTConfig, QwenAudioSTTProvider,
};
use std::sync::Arc;

pub(super) struct QwenAudio;

impl SttVendor for QwenAudio {
    const NAME: &'static str = "qwen_audio";
    const LABEL: &'static str = "QwenAudioSTT";
    const BUILD: Option<Builder> = Some(build);
    const INLINE_AUDIO: bool = true;
    const REMOTE_AUDIO: bool = true;

    fn failure(error: &roomkit::ChannelError) -> Failure {
        if let Some(input) = error.downcast_ref::<QwenAudioInputError>() {
            return RecognitionFailure::invalid_input(input);
        }
        let code = QwenAudioError::of(error).map(|error| error.code.clone());
        let failure = error.downcast_ref::<ProviderError>().cloned();
        let failure = failure.unwrap_or_else(|| {
            // Everything else is the connection's doing.
            let status_code = error
                .downcast_ref::<UpgradeRefusal>()
                .map(|refusal| refusal.status.as_u16());
            ProviderError::new(
                "the connection failed",
                ProviderErrorOptions {
                    provider: Self::LABEL.to_owned(),
                    status_code,
                    retryable: matches!(status_code, None | Some(408 | 429 | 500..=599)),
                    ..Default::default()
                },
            )
        });
        RecognitionFailure::translate(failure, code, None)
    }
}

fn build(config: &str, key: Option<String>) -> Result<Arc<dyn SttProvider>, String> {
    let mut options: QwenAudioSTTConfig =
        serde_json::from_str(config).map_err(|_| "invalid Qwen Audio recognition settings")?;
    options.api_key = key.unwrap_or_default();
    let provider = QwenAudioSTTProvider::new(options).map_err(|e| e.to_string())?;
    Ok(Arc::new(provider))
}

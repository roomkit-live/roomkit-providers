//! Typed decisions with the `Gemini` classifier.
use crate::classifier::{Backend, ClassifierVendor, Config};
use roomkit_providers_gemini::{GeminiClassifier, GeminiClassifierOptions};
use std::{sync::Arc, time::Duration};

pub(super) struct Gemini;

impl ClassifierVendor for Gemini {
    const NAME: &'static str = "gemini";

    fn build(
        config: &str,
        key: Option<String>,
        timeout: Duration,
    ) -> Result<Arc<dyn Backend>, String> {
        let config: Config =
            serde_json::from_str(config).map_err(|_| "invalid classifier configuration")?;
        let mut options = GeminiClassifierOptions {
            timeout,
            ..Default::default()
        };
        if let Some(model) = config.model {
            options.model = model;
        }
        GeminiClassifier::new(key.as_deref(), options)
            .map(|classifier| -> Arc<dyn Backend> { Arc::new(classifier) })
            .map_err(|e| e.to_string())
    }
}

//! Typed decisions with the `OpenAi` classifier.
use crate::classifier::{Backend, ClassifierVendor, Config};
use roomkit_providers_openai::{OpenAiClassifier, OpenAiClassifierOptions};
use std::{sync::Arc, time::Duration};

pub(super) struct OpenAi;

impl ClassifierVendor for OpenAi {
    const NAME: &'static str = "openai";

    fn build(
        config: &str,
        key: Option<String>,
        timeout: Duration,
    ) -> Result<Arc<dyn Backend>, String> {
        let config: Config =
            serde_json::from_str(config).map_err(|_| "invalid classifier configuration")?;
        let mut options = OpenAiClassifierOptions {
            timeout,
            ..Default::default()
        };
        if let Some(model) = config.model {
            options.model = model;
        }
        OpenAiClassifier::new(key.as_deref(), options)
            .map(|classifier| -> Arc<dyn Backend> { Arc::new(classifier) })
            .map_err(|e| e.to_string())
    }
}

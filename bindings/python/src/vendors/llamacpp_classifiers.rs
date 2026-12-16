//! Typed decisions with the `LlamaCpp` classifier.
use crate::classifier::{Backend, ClassifierVendor};
use roomkit_providers_llamacpp::{LlamaCppClassifier, LlamaCppConfig};
use std::{sync::Arc, time::Duration};

pub(super) struct LlamaCpp;

impl ClassifierVendor for LlamaCpp {
    const NAME: &'static str = "llamacpp";

    fn build(
        config: &str,
        _key: Option<String>,
        timeout: Duration,
    ) -> Result<Arc<dyn Backend>, String> {
        let mut config: LlamaCppConfig =
            serde_json::from_str(config).map_err(|_| "invalid local server configuration")?;
        config.timeout = timeout;
        LlamaCppClassifier::new(config)
            .map(|classifier| -> Arc<dyn Backend> { Arc::new(classifier) })
            .map_err(|e| e.to_string())
    }
}

impl Backend for LlamaCppClassifier {
    fn start(&self) -> roomkit_ai::classifiers::ClassifierFuture<'_, ()> {
        Box::pin(async move { Ok(self.start().await?) })
    }
}

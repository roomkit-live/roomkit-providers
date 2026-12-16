//! Typed decisions with the `SystemOne` classifier.
use crate::classifier::{Backend, ClassifierVendor, Config};
use roomkit_providers_system_one::{SystemOneClassifier, SystemOneClassifierOptions};
use std::{sync::Arc, time::Duration};

pub(super) struct SystemOne;

impl ClassifierVendor for SystemOne {
    const NAME: &'static str = "system_one";

    fn build(
        config: &str,
        key: Option<String>,
        timeout: Duration,
    ) -> Result<Arc<dyn Backend>, String> {
        let config: Config =
            serde_json::from_str(config).map_err(|_| "invalid classifier configuration")?;
        SystemOneClassifier::new(
            config.base_url.as_deref().ok_or("base_url is required")?,
            config.model.as_deref().ok_or("model is required")?,
            SystemOneClassifierOptions {
                api_key: key,
                timeout,
            },
        )
        .map(|classifier| -> Arc<dyn Backend> { Arc::new(classifier) })
        .map_err(|e| e.to_string())
    }
}

impl Backend for SystemOneClassifier {}

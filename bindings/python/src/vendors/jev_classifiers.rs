//! Typed decisions with the `Jev` classifier.
use crate::classifier::{Backend, ClassifierVendor, Config};
use roomkit_providers_jev::{JevClassifier, JevClassifierOptions};
use std::{sync::Arc, time::Duration};

pub(super) struct Jev;

impl ClassifierVendor for Jev {
    const NAME: &'static str = "jev";

    fn build(
        config: &str,
        key: Option<String>,
        timeout: Duration,
    ) -> Result<Arc<dyn Backend>, String> {
        let config: Config =
            serde_json::from_str(config).map_err(|_| "invalid classifier configuration")?;
        JevClassifier::new(
            key.as_deref(),
            JevClassifierOptions {
                model: config.model,
                timeout,
                client: None,
            },
        )
        .map(|classifier| -> Arc<dyn Backend> { Arc::new(classifier) })
        .map_err(|e| e.to_string())
    }
}

impl Backend for JevClassifier {}

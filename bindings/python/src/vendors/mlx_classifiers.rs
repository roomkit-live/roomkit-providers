//! Local MLX decisions with a caller-supplied Python environment.
use crate::classifier::{Backend, ClassifierVendor};
use roomkit_providers_mlx::{MlxClassifier, MlxClassifierOptions};
use std::{path::PathBuf, sync::Arc, time::Duration};

pub(super) struct Mlx;

#[derive(serde::Deserialize)]
struct Config {
    model_dir: PathBuf,
    python_executable: PathBuf,
}

impl ClassifierVendor for Mlx {
    const NAME: &'static str = "mlx";

    fn build(
        config: &str,
        _key: Option<String>,
        timeout: Duration,
    ) -> Result<Arc<dyn Backend>, String> {
        let config: Config =
            serde_json::from_str(config).map_err(|_| "invalid MLX classifier configuration")?;
        MlxClassifier::new(
            config.model_dir,
            config.python_executable,
            MlxClassifierOptions { timeout },
        )
        .map(|classifier| -> Arc<dyn Backend> { Arc::new(classifier) })
        .map_err(|e| e.to_string())
    }
}

impl Backend for MlxClassifier {
    fn start(&self) -> roomkit_ai::classifiers::ClassifierFuture<'_, ()> {
        Box::pin(async move { Ok(self.start().await?) })
    }
}

//! Optional local speaker-conditioned speech recognition.

use crate::stt::{Builder, SttVendor};
#[cfg(feature = "parakeet")]
use roomkit::voice::SttProvider;
#[cfg(feature = "parakeet")]
use std::sync::Arc;

pub(super) struct Parakeet;

impl SttVendor for Parakeet {
    const NAME: &'static str = "parakeet";
    const LABEL: &'static str = "ParakeetMultitalkerStt";

    #[cfg(feature = "parakeet")]
    const BUILD: Option<Builder> = Some(build);

    #[cfg(not(feature = "parakeet"))]
    const BUILD: Option<Builder> = None;
}

#[cfg(feature = "parakeet")]
fn build(config: &str, _key: Option<String>) -> Result<Arc<dyn SttProvider>, String> {
    #[derive(serde::Deserialize)]
    struct Config {
        model_dir: std::path::PathBuf,
        diarizer_path: std::path::PathBuf,
    }
    let config: Config = serde_json::from_str(config).map_err(|e| e.to_string())?;
    let stt = roomkit_providers_nemotron::ParakeetMultitalkerStt::new(
        config.model_dir,
        config.diarizer_path,
    )
    .map_err(|e| e.to_string())?;
    Ok(Arc::new(stt))
}

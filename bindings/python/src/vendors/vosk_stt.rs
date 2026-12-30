//! Open the installed Vosk library for the shared native STT bridge.

use crate::stt::{Builder, SttVendor};
use roomkit::voice::SttProvider;
use roomkit_providers_vosk::{VoskSttOptions, VoskSttProvider};
use std::{path::PathBuf, sync::Arc};

pub(super) struct Vosk;

impl SttVendor for Vosk {
    const NAME: &'static str = "vosk";
    const LABEL: &'static str = "VoskSttProvider";
    const BUILD: Option<Builder> = Some(build);
}

fn build(config: &str, library: Option<String>) -> Result<Arc<dyn SttProvider>, String> {
    #[derive(serde::Deserialize)]
    struct Config {
        model_dir: PathBuf,
        #[serde(flatten)]
        options: VoskSttOptions,
    }
    let config: Config = serde_json::from_str(config).map_err(|_| "invalid Vosk config")?;
    let library = library.ok_or("missing Vosk installation")?;
    let stt = VoskSttProvider::new(library, config.model_dir, &config.options)
        .map_err(|e| e.to_string())?;
    Ok(Arc::new(stt))
}

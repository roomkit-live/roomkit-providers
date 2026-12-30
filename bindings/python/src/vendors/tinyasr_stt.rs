//! Build the recognizer of one language pack for the shared native STT bridge.

use crate::stt::{Builder, SttVendor};
use roomkit::voice::SttProvider;
use roomkit_providers_tinyasr::{TinyAsrSttOptions, TinyAsrSttProvider};
use std::{path::PathBuf, sync::Arc};

pub(super) struct TinyAsr;

impl SttVendor for TinyAsr {
    const NAME: &'static str = "tinyasr";
    const LABEL: &'static str = "TinyAsrSttProvider";
    const BUILD: Option<Builder> = Some(build);
}

fn build(config: &str, _key: Option<String>) -> Result<Arc<dyn SttProvider>, String> {
    #[derive(serde::Deserialize)]
    struct Config {
        model_path: PathBuf,
        #[serde(flatten)]
        options: TinyAsrSttOptions,
    }
    let config: Config = serde_json::from_str(config).map_err(|_| "invalid TinyASR config")?;
    let stt =
        TinyAsrSttProvider::new(config.model_path, &config.options).map_err(|e| e.to_string())?;
    Ok(Arc::new(stt))
}

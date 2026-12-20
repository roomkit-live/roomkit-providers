//! Build an embedded recognizer for the shared native STT bridge.

use crate::stt::{Builder, SttVendor};
use roomkit::voice::SttProvider;
use roomkit_providers_transcribe_cpp::{TranscribeCppSttOptions, TranscribeCppSttProvider};
use std::{path::PathBuf, sync::Arc};

pub(super) struct TranscribeCpp;

impl SttVendor for TranscribeCpp {
    const NAME: &'static str = "transcribe_cpp";
    const LABEL: &'static str = "TranscribeCppSttProvider";
    const BUILD: Option<Builder> = Some(build);
}

fn build(config: &str, _key: Option<String>) -> Result<Arc<dyn SttProvider>, String> {
    #[derive(serde::Deserialize)]
    struct Config {
        model_path: PathBuf,
        #[serde(flatten)]
        options: TranscribeCppSttOptions,
    }
    let config: Config =
        serde_json::from_str(config).map_err(|_| "invalid transcribe.cpp config")?;
    let stt = TranscribeCppSttProvider::new(config.model_path, &config.options)
        .map_err(|e| e.to_string())?;
    Ok(Arc::new(stt))
}

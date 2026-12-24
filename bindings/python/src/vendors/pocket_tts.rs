//! The trusted runtime path is resolved independently of user-supplied model options.
use crate::{sms_vendor::Keys, tts::TtsVendor};
use roomkit::voice::TtsProvider;
use roomkit_providers_pocket_tts::{PocketTtsConfig, PocketTtsProvider};
use std::{path::PathBuf, sync::Arc};

pub(super) struct Pocket;
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Export {
    directory: PathBuf,
    voice: String,
}

impl TtsVendor for Pocket {
    const NAME: &'static str = "pocket";
    fn build(config: &str, _: Keys, library: Option<&str>) -> Result<Arc<dyn TtsProvider>, String> {
        let path = library.ok_or("missing Sherpa-ONNX installation")?;
        let options: Export =
            serde_json::from_str(config).map_err(|_| "invalid Pocket export settings")?;
        let model = PocketTtsConfig::from_directory(&options.directory, &options.voice)
            .map_err(|e| e.to_string())?;
        Ok(Arc::new(
            PocketTtsProvider::with_runtime(model, path).map_err(|e| e.to_string())?,
        ))
    }
}

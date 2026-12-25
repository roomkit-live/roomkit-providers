//! Build the MLX recognizer on the shared native STT bridge.

use crate::stt::{Builder, SttVendor};
use roomkit::voice::SttProvider;
use roomkit_providers_mlx_audio::{MlxAudioSttOptions, MlxAudioSttProvider};
use std::{path::PathBuf, sync::Arc};

pub(super) struct MlxAudio;

impl SttVendor for MlxAudio {
    const NAME: &'static str = "mlx_audio";
    const LABEL: &'static str = "MlxAudioSttProvider";
    const BUILD: Option<Builder> = Some(build);
}

fn build(config: &str, _key: Option<String>) -> Result<Arc<dyn SttProvider>, String> {
    #[derive(serde::Deserialize)]
    struct Config {
        model_dir: PathBuf,
        python_executable: PathBuf,
        #[serde(default)]
        word_timestamps: bool,
        #[serde(flatten)]
        options: MlxAudioSttOptions,
    }
    let config: Config = serde_json::from_str(config).map_err(|_| "invalid MLX Audio config")?;
    let stt = MlxAudioSttProvider::new_with_word_timestamps(
        config.model_dir,
        config.python_executable,
        config.options,
        config.word_timestamps,
    )
    .map_err(|e| e.to_string())?;
    Ok(Arc::new(stt))
}

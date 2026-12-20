//! Nova and Flux share the same native recognizer.
use crate::stt::{Builder, SttVendor};
use roomkit::voice::SttProvider;
use roomkit_providers_deepgram::{DeepgramConfig, DeepgramSttProvider};
use std::sync::Arc;

pub(super) struct Deepgram;

impl SttVendor for Deepgram {
    const NAME: &'static str = "deepgram";
    const LABEL: &'static str = "DeepgramSTT";
    const BUILD: Option<Builder> = Some(build);
}

#[derive(serde::Deserialize)]
struct Settings {
    model: String,
    language: Option<String>,
    keyterm: Vec<String>,
    eot_threshold: Option<f64>,
    eot_timeout_ms: Option<u64>,
    mip_opt_out: bool,
}

fn build(config: &str, key: Option<String>) -> Result<Arc<dyn SttProvider>, String> {
    let options: Settings =
        serde_json::from_str(config).map_err(|_| "invalid Deepgram STT settings")?;
    let key = key
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic()))
        .ok_or("invalid Deepgram API key")?;
    let mut cfg = DeepgramConfig::new(key);
    cfg.model = options.model;
    if !cfg.is_flux() && cfg.model != "nova-3" {
        return Err("expected a supported Flux or Nova-3 model".into());
    }
    if let Some(language) = options.language {
        cfg.language = language;
    } else if cfg.is_flux() {
        cfg.language.clear();
    }
    cfg.keyterm = options.keyterm;
    cfg.eot_threshold = options.eot_threshold;
    cfg.eot_timeout_ms = options.eot_timeout_ms;
    cfg.mip_opt_out = options.mip_opt_out;
    Ok(Arc::new(
        DeepgramSttProvider::new(cfg).map_err(|e| e.to_string())?,
    ))
}

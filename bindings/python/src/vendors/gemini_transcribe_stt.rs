//! Gemini Live shares the duplex speech bridge with other streaming vendors.
use crate::{
    errors::Failure,
    stt::{Builder, SttVendor},
};
use roomkit::voice::SttProvider;
use roomkit_providers_gemini::stt::{GeminiTranscribeConfig, GeminiTranscribeProvider};
use std::sync::Arc;

pub(super) struct Live;
impl SttVendor for Live {
    const NAME: &'static str = "gemini_transcribe";
    const LABEL: &'static str = "GeminiTranscribe";
    const BUILD: Option<Builder> = Some(build);
    const FLUSH_ON_INPUT_ERROR: bool = false;
    fn failure(e: &roomkit::ChannelError) -> Failure {
        super::gemini_recording_stt::failure(e, Self::LABEL)
    }
}
fn build(config: &str, key: Option<String>) -> Result<Arc<dyn SttProvider>, String> {
    let mut cfg: GeminiTranscribeConfig =
        serde_json::from_str(config).map_err(|_| "invalid Gemini Live settings")?;
    cfg.api_key = key.unwrap_or_default();
    Ok(Arc::new(
        GeminiTranscribeProvider::new(cfg).map_err(|e| e.to_string())?,
    ))
}

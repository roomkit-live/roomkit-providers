//! Reuse the installation's CPU or CUDA runtime without selecting a model.
use crate::{
    errors::Failure,
    stt::{Builder, RecognitionFailure, SttVendor},
};
use roomkit::voice::SttProvider;
use roomkit_providers_sherpa_onnx::{SherpaOnnxSttOptions, SherpaOnnxSttProvider};
use std::sync::Arc;

pub(super) struct SherpaOnnx;
impl SttVendor for SherpaOnnx {
    const NAME: &'static str = "sherpa_onnx";
    const LABEL: &'static str = "SherpaOnnxSTT";
    const BUILD: Option<Builder> = Some(build);

    fn failure(error: &roomkit::ChannelError) -> Failure {
        if let Some(input) = error.downcast_ref::<std::io::Error>()
            && input.kind() == std::io::ErrorKind::InvalidInput
        {
            return RecognitionFailure::invalid_input(input);
        }
        Failure::refused(&error.to_string(), Self::LABEL)
    }
}

fn build(config: &str, library: Option<String>) -> Result<Arc<dyn SttProvider>, String> {
    let options: SherpaOnnxSttOptions =
        serde_json::from_str(config).map_err(|_| "invalid Sherpa-ONNX STT settings")?;
    let path = library.ok_or("missing Sherpa-ONNX installation")?;
    let provider =
        SherpaOnnxSttProvider::with_runtime(options, path).map_err(|err| err.to_string())?;
    Ok(Arc::new(provider))
}

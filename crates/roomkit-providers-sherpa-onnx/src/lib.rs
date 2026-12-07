//! Local sherpa-onnx voice providers for RoomKit.
mod denoiser;
mod model_file;
mod stream;
mod vad;
pub use vad::{SherpaOnnxVadConfig, SherpaOnnxVadProvider};
mod stt;
mod wake;
pub use wake::{SherpaOnnxWakeWordConfig, SherpaOnnxWakeWordDetector};

pub use denoiser::SherpaOnnxDenoiserProvider;

pub use stt::{SherpaOnnxSttConfig, SherpaOnnxSttProvider};

/// On-device voice synthesis and its native model interface.
pub mod tts;
pub use tts::{KokoroFrench, SherpaOnnxTtsProvider};

//! Local sherpa-onnx voice providers for RoomKit.
mod denoiser;
mod stream;
mod stt;

pub use denoiser::SherpaOnnxDenoiserProvider;

pub use stt::{SherpaOnnxSttConfig, SherpaOnnxSttProvider};

/// On-device voice synthesis and its native model interface.
pub mod tts;
pub use tts::{KokoroFrench, SherpaOnnxTtsProvider};

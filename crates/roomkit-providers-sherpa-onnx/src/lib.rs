//! Local sherpa-onnx voice providers for RoomKit.
#[cfg(feature = "linked")]
mod denoiser;
#[cfg(feature = "linked")]
mod model_file;
#[cfg(feature = "linked")]
mod stream;
#[cfg(feature = "linked")]
mod vad;
#[cfg(feature = "linked")]
pub use vad::{SherpaOnnxVadConfig, SherpaOnnxVadProvider};
mod stt;
#[cfg(feature = "linked")]
mod wake;
#[cfg(feature = "linked")]
pub use wake::{SherpaOnnxWakeWordConfig, SherpaOnnxWakeWordDetector};

#[cfg(feature = "linked")]
pub use denoiser::SherpaOnnxDenoiserProvider;

#[cfg(feature = "linked")]
pub use stt::SherpaOnnxSttConfig;
pub use stt::{SherpaOnnxSttMode, SherpaOnnxSttOptions, SherpaOnnxSttProvider};

/// On-device voice synthesis and its native model interface.
#[cfg(feature = "linked")]
pub mod tts;
#[cfg(feature = "linked")]
pub use tts::{KokoroFrench, SherpaOnnxTtsProvider};

//! Qwen Audio speech recognition, synthesis and voice cloning on `QwenCloud`.
//!
//! The two streaming services share one task protocol over a WebSocket.
//! Recordings and custom voices go over HTTPS. An API key belongs to one
//! region, and every address derives from it.
mod library;
mod service;
mod stt;
mod task;
mod tts;

pub use library::{QwenVoiceLibrary, QwenVoiceLibraryConfig};
pub use service::QwenAudioError;
pub use stt::{QwenAudioInputError, QwenAudioSTTConfig, QwenAudioSTTProvider};
pub use tts::{QwenAudioTTSConfig, QwenAudioTTSProvider};

type Result<T> = std::result::Result<T, roomkit::ChannelError>;

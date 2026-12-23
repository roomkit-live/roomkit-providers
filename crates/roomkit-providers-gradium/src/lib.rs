//! Gradium's streaming speech recognition and synthesis on the RoomKit voice interfaces.
mod config;
mod input_trace;
mod pcm;
mod stt;
mod tts;
mod turn;
mod wire;

pub use config::{GradiumSttConfig, GradiumTtsConfig};
pub use pcm::GradiumInputError;
pub use stt::GradiumSttProvider;
pub use tts::{GradiumDialogueEvent, GradiumTtsProvider};

#[cfg(test)]
mod tests;

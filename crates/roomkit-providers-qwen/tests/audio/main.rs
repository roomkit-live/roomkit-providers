//! The Qwen Audio services against local peers.
#![expect(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "each script pins the requests and replies it expects"
)]
mod library;
mod stt;
mod support;
mod tts;

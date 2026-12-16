//! A turn-by-turn conversation through Deepgram, Claude and ElevenLabs.
#![expect(
    clippy::print_stdout,
    reason = "show the transcript and the agent's reply"
)]

mod assistant;
#[path = "../shared/voice_classifier.rs"]
mod classifier;
mod conversation;
mod decisions;
#[path = "../shared/voice_deepgram.rs"]
mod deepgram;
#[path = "../shared/voice_device.rs"]
mod device;
mod endpoint_trace;
mod input;
mod input_level;
mod models;
mod output;
#[cfg(test)]
mod playback;
mod recognition;
mod routing;
#[cfg(test)]
mod routing_tests;
mod speaking_demo;
#[cfg(test)]
mod stream_tests;
mod text;
mod timing;

use assistant::Assistant;
use conversation::Conversation;
use roomkit::ChannelError;
use roomkit_providers_elevenlabs::{ElevenLabsConfig, ElevenLabsTtsProvider};
#[cfg(test)]
use std::sync::Arc;
use std::{env, time::Instant};
use timing::ReplyTiming;

mod diagnostics;
mod voice;

const DEFAULT_MODEL: &str = "claude-haiku-5-5";
const REASONING_EFFORT: &str = "low";

#[tokio::main]
async fn main() -> Result<(), ChannelError> {
    let startup = Instant::now();
    let audio = match input::from_args()? {
        input::Input::Text => return text::run().await,
        input::Input::SpeakingDemo => return speaking_demo::run().await,
        input::Input::Microphone => None,
        input::Input::Recording(audio) => Some(audio),
    };
    if env::var("DEEPGRAM_TRACE_ENDPOINTS").as_deref() == Ok("1") {
        endpoint_trace::install()?;
    }
    let stt = deepgram::open()?;

    let assistant = Assistant::from_env().await?;
    let mut config = ElevenLabsConfig::new(env::var("ELEVENLABS_API_KEY")?);
    config.stream_input = true;
    config.output_format = "pcm_16000".into();
    if let Ok(model) = env::var("ELEVENLABS_MODEL_ID") {
        config.model_id = model;
    }
    if let Ok(voice) = env::var("ELEVENLABS_VOICE_ID") {
        config.voice_id = voice;
    }
    let tts = ElevenLabsTtsProvider::new(config)?;
    voice::run(assistant, stt, tts, audio, startup).await
}

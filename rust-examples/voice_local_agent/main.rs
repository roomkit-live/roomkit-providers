//! A turn-by-turn conversation through Deepgram, Claude and ElevenLabs.
#![expect(
    clippy::print_stdout,
    reason = "show the transcript and the agent's reply"
)]

mod conversation;
mod device;
mod input;
mod output;
mod playback;
#[cfg(test)]
mod stream_tests;

use conversation::Conversation;
use device::Device;
use roomkit::{
    ChannelError,
    voice::{SttProvider, TtsProvider, pipeline::DuplexTurns},
};
use roomkit_ai::AiProvider;
use roomkit_providers_anthropic::{Anthropic, AnthropicConfig};
use roomkit_providers_deepgram::{DeepgramConfig, DeepgramSttProvider, Endpointing};
use roomkit_providers_elevenlabs::{ElevenLabsConfig, ElevenLabsTtsProvider};
use std::{env, sync::Arc};

const DEFAULT_MODEL: &str = "claude-haiku-5-5";
const REASONING_EFFORT: &str = "low";

#[tokio::main]
async fn main() -> Result<(), ChannelError> {
    let input = input::from_args()?;
    let mut config = DeepgramConfig::new(env::var("DEEPGRAM_API_KEY")?);
    config.model = env::var("DEEPGRAM_MODEL").unwrap_or_else(|_| "nova-3".into());
    config.language = env::var("STT_LANGUAGE").unwrap_or_else(|_| "fr".into());
    config.endpointing = Endpointing::Milliseconds(600);
    config.utterance_end_ms = Some(1200);
    let stt = DeepgramSttProvider::new(config)?;

    let model = env::var("ANTHROPIC_MODEL").unwrap_or_else(|_| DEFAULT_MODEL.into());
    let claude = Anthropic::new(AnthropicConfig::new(env::var("ANTHROPIC_API_KEY")?, model))?;
    let mut config = ElevenLabsConfig::new(env::var("ELEVENLABS_API_KEY")?);
    config.stream_input = true;
    config.output_format = "pcm_16000".into();
    if let Ok(model) = env::var("ELEVENLABS_MODEL_ID") {
        config.model_id = model;
    }
    let tts = ElevenLabsTtsProvider::new(config)?;
    let voice = env::var("ELEVENLABS_VOICE_ID").ok();

    println!(
        "LLM: {} (requested reasoning effort: {REASONING_EFFORT})",
        claude.model_name()
    );
    let room = Conversation::open(claude).await?;
    let session = room.session()?;
    let (device, audio) = Device::open(Arc::clone(&session), input).await?;
    let turns = DuplexTurns::new(stt.transcribe_stream(audio, None));
    println!("Listening. Speak over the reply to interrupt. Press Ctrl+C to quit.");
    let result = tokio::select! {
        result = converse(turns, &room, &device, &tts, voice.as_deref()) => result,
        failed = device.failed() => failed,
        stopped = tokio::signal::ctrl_c() => stopped.map_err(Into::into),
    };
    let closed = device.close().await;
    result.and(closed).and(room.close().await)
}

async fn converse(
    mut turns: DuplexTurns<'_>,
    room: &Conversation,
    device: &Device,
    tts: &impl TtsProvider,
    voice: Option<&str>,
) -> Result<(), ChannelError> {
    while let Some(words) = turns.next_turn().await? {
        println!("You: {words}");
        let (turn, superseded) = turns.during_reply(room.start(words)).await?;
        playback::respond(&mut turns, room, device, tts, voice, turn, superseded).await?;
    }
    Ok(())
}

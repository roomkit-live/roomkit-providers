//! A turn-by-turn conversation through Deepgram, Claude and ElevenLabs.
#![expect(
    clippy::print_stdout,
    reason = "show the transcript and the agent's reply"
)]

mod conversation;
mod input;
#[path = "../../crates/roomkit-providers-elevenlabs/examples/tts_elevenlabs_speaker/output.rs"]
mod output;
mod utterance;

use conversation::Conversation;
use futures_util::TryStreamExt;
use roomkit::{
    ChannelError,
    voice::{SttProvider, TtsProvider},
};
use roomkit_providers_anthropic::{Anthropic, AnthropicConfig};
use roomkit_providers_deepgram::{DeepgramConfig, DeepgramSttProvider, Endpointing};
use roomkit_providers_elevenlabs::{ElevenLabsConfig, ElevenLabsTtsProvider};
use std::env;
use tokio::io::AsyncWriteExt;

#[tokio::main]
async fn main() -> Result<(), ChannelError> {
    let input = input::Input::from_args()?;
    let mut config = DeepgramConfig::new(env::var("DEEPGRAM_API_KEY")?);
    config.model = env::var("DEEPGRAM_MODEL").unwrap_or_else(|_| "nova-3".into());
    config.language = env::var("STT_LANGUAGE").unwrap_or_else(|_| "fr".into());
    config.endpointing = Endpointing::Milliseconds(600);
    let stt = DeepgramSttProvider::new(config)?;

    let model = env::var("ANTHROPIC_MODEL").unwrap_or_else(|_| "claude-sonnet-5-5".into());
    let claude = Anthropic::new(AnthropicConfig::new(env::var("ANTHROPIC_API_KEY")?, model))?;
    let mut config = ElevenLabsConfig::new(env::var("ELEVENLABS_API_KEY")?);
    config.output_format = "pcm_16000".into();
    if let Ok(model) = env::var("ELEVENLABS_MODEL_ID") {
        config.model_id = model;
    }
    let tts = ElevenLabsTtsProvider::new(config)?;
    let voice = env::var("ELEVENLABS_VOICE_ID").ok();

    let room = Conversation::open(claude).await?;
    let result = tokio::select! {
        result = converse(input, &room, &stt, &tts, voice.as_deref()) => result,
        stopped = tokio::signal::ctrl_c() => stopped.map_err(Into::into),
    };
    let closed = room.close().await;
    result.and(closed)
}

async fn converse(
    mut input: input::Input,
    room: &Conversation,
    stt: &impl SttProvider,
    tts: &impl TtsProvider,
    voice: Option<&str>,
) -> Result<(), ChannelError> {
    while let Some(audio) = input.next_turn()? {
        println!("Listening. Pause to send your turn. Press Ctrl+C to quit.");
        let Some(words) = utterance::listen(stt.transcribe_stream(audio, None)).await? else {
            return Err("Deepgram closed the stream before the end of a spoken turn".into());
        };
        println!("You: {words}");
        let reply = room.reply(words).await?;
        println!("Claude: {reply}");
        let mut speech = tts.synthesize_stream(&reply, voice, None);
        let mut speaker = output::Output::open(false)?;
        while let Some(chunk) = speech.try_next().await? {
            speaker.writer.write_all(&chunk.data).await?;
        }
        speaker.finish().await?;
    }
    Ok(())
}

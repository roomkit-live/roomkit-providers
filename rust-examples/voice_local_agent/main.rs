//! A turn-by-turn conversation through Deepgram, Claude and ElevenLabs.
#![expect(
    clippy::print_stdout,
    reason = "show the transcript and the agent's reply"
)]

mod conversation;
mod device;
mod input;

use conversation::Conversation;
use device::{Device, Heard};
use roomkit::{
    ChannelError,
    model::EventContent,
    voice::{SttProvider, TtsProvider, VoiceSession, pipeline::DuplexTurns},
};
use roomkit_providers_anthropic::{Anthropic, AnthropicConfig};
use roomkit_providers_deepgram::{DeepgramConfig, DeepgramSttProvider, Endpointing};
use roomkit_providers_elevenlabs::{ElevenLabsConfig, ElevenLabsTtsProvider};
use std::{env, sync::Arc};

#[tokio::main]
async fn main() -> Result<(), ChannelError> {
    let input = input::from_args()?;
    let mut config = DeepgramConfig::new(env::var("DEEPGRAM_API_KEY")?);
    config.model = env::var("DEEPGRAM_MODEL").unwrap_or_else(|_| "nova-3".into());
    config.language = env::var("STT_LANGUAGE").unwrap_or_else(|_| "fr".into());
    config.endpointing = Endpointing::Milliseconds(600);
    config.utterance_end_ms = Some(1200);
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
    let session = room.session()?;
    let (device, audio) = Device::open(Arc::clone(&session), input).await?;
    let turns = DuplexTurns::new(stt.transcribe_stream(audio, None));
    println!("Listening. Speak over the reply to interrupt. Press Ctrl+C to quit.");
    let result = tokio::select! {
        result = converse(turns, &room, &device, &session, &tts, voice.as_deref()) => result,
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
    session: &VoiceSession,
    tts: &impl TtsProvider,
    voice: Option<&str>,
) -> Result<(), ChannelError> {
    while let Some(words) = turns.next_turn().await? {
        println!("You: {words}");
        let (answer, superseded) = turns.during_reply(room.reply(words)).await?;
        let EventContent::Text(text) = &answer.content else {
            return Err("expected a spoken answer".into());
        };
        println!("Claude: {}", text.body);
        let start = device.begin();
        if superseded {
            room.superseded(&answer).await?;
            continue;
        }
        if turns
            .during_playback(
                &text.body,
                || device.guard(start),
                device.speak(tts, &text.body, voice, start),
            )
            .await?
        {
            match device.interrupt(start) {
                Heard::Nothing => room.superseded(&answer).await?,
                Heard::Part { ms, percentage } => {
                    println!("Interrupted after {ms} ms.");
                    room.interrupted(&answer, ms, percentage, session).await?;
                }
                Heard::All => (),
            }
        }
    }
    Ok(())
}

//! A turn-by-turn conversation through Deepgram, Claude and ElevenLabs.
#![expect(
    clippy::print_stdout,
    reason = "show the transcript and the agent's reply"
)]

mod assistant;
mod conversation;
mod decisions;
mod deepgram;
mod device;
mod input;
mod input_level;
mod models;
mod output;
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
use device::Device;
use recognition::RecognitionTiming;
use roomkit::model::ChannelType;
use roomkit::{
    ChannelError,
    voice::{TtsProvider, pipeline::DuplexTurns},
};
use roomkit_providers_elevenlabs::{ElevenLabsConfig, ElevenLabsTtsProvider};
use std::{env, sync::Arc, time::Instant};
use timing::ReplyTiming;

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
    let stt = deepgram::open()?;

    let assistant = Assistant::from_env()?;
    let mut config = ElevenLabsConfig::new(env::var("ELEVENLABS_API_KEY")?);
    config.stream_input = true;
    config.output_format = "pcm_16000".into();
    if let Ok(model) = env::var("ELEVENLABS_MODEL_ID") {
        config.model_id = model;
    }
    let tts = ElevenLabsTtsProvider::new(config)?;
    let voice = env::var("ELEVENLABS_VOICE_ID").ok();

    let room = Conversation::open(assistant, ChannelType::VOICE).await?;
    let session = room.session()?;
    let (device, audio) = Device::open(Arc::clone(&session), audio).await?;
    let recognition = RecognitionTiming::default();
    let turns = recognition.listen(&stt, audio);
    println!(
        "Listening (local setup {} ms). Speak over the reply to interrupt. Press Ctrl+C to quit.",
        startup.elapsed().as_millis()
    );
    let result = tokio::select! {
        result = converse(turns, &recognition, &room, &device, &tts, voice.as_deref()) => result,
        failed = device.failed() => failed,
        stopped = tokio::signal::ctrl_c() => stopped.map_err(Into::into),
    };
    let closed = device.close().await;
    result.and(closed).and(room.close().await)
}

async fn converse(
    mut turns: DuplexTurns<'_>,
    recognition: &RecognitionTiming,
    room: &Conversation,
    device: &Device,
    tts: &impl TtsProvider,
    voice: Option<&str>,
) -> Result<(), ChannelError> {
    while let Some((words, endpoint)) = recognition.next_turn(&mut turns).await? {
        let timing = Arc::new(ReplyTiming::new());
        println!("You: {words}");
        if let Some(endpoint) = endpoint {
            endpoint.report();
        }
        let reply = async {
            let (turn, superseded) = turns
                .during_reply(room.start(words, Arc::clone(&timing)))
                .await?;
            playback::respond(&mut turns, room, device, tts, voice, turn, superseded).await
        }
        .await;
        println!("{timing}");
        reply?;
    }
    Ok(())
}

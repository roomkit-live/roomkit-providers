//! Speak one sentence on the local speaker, or write its PCM to standard output.
mod offline;
mod output;

use futures_util::TryStreamExt;
use roomkit::{ChannelError, voice::TtsProvider};
use roomkit_providers_elevenlabs::{ElevenLabsConfig, ElevenLabsTtsProvider};
use tokio::io::AsyncWriteExt;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), ChannelError> {
    let mut args = std::env::args().skip(1).peekable();
    if args.peek().is_some_and(|a| a == "--check") {
        return offline::check().await;
    }
    let key = match std::env::var("ELEVENLABS_API_KEY") {
        Ok(key) => key,
        Err(std::env::VarError::NotPresent) if args.peek().is_none() => {
            return offline::check().await;
        }
        Err(error) => return Err(format!("ELEVENLABS_API_KEY: {error}").into()),
    };
    let raw = args.next_if(|a| a == "--stdout").is_some();
    let text = args.collect::<Vec<_>>().join(" ");
    let text = if text.is_empty() {
        "Hello, this is RoomKit speaking."
    } else {
        &text
    };
    let mut config = ElevenLabsConfig::new(key);
    config.output_format = "pcm_16000".into();
    let provider = ElevenLabsTtsProvider::new(config)?;
    let voice = std::env::var("ELEVENLABS_VOICE_ID").ok();
    let mut audio = provider.synthesize_stream(text, voice.as_deref(), None);
    let mut output = output::Output::open(raw)?;
    while let Some(chunk) = audio.try_next().await? {
        output.writer.write_all(&chunk.data).await?;
    }
    output.finish().await
}

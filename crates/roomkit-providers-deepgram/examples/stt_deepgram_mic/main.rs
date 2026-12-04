//! Transcribe microphone audio. Press Ctrl+C to finish the current phrase.
#![expect(clippy::print_stdout, reason = "the example displays recognized words")]

mod input;

use futures_util::TryStreamExt;
use roomkit::{ChannelError, voice::SttProvider};
use roomkit_providers_deepgram::{DeepgramConfig, DeepgramSttProvider};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), ChannelError> {
    let mut config = DeepgramConfig::new(std::env::var("DEEPGRAM_API_KEY")?);
    config.language = std::env::var("STT_LANGUAGE").unwrap_or_else(|_| "fr".into());
    let recognizer = DeepgramSttProvider::new(config)?;
    let audio = input::audio()?;
    let mut results = recognizer.transcribe_stream(audio, None);
    while let Some(result) = results.try_next().await? {
        if result.is_final {
            println!("{}", result.text);
        } else {
            println!("… {}", result.text);
        }
    }
    Ok(())
}

//! Configure the recognizer and its optional endpoint diagnostics.
use roomkit::ChannelError;
use roomkit_providers_deepgram::{DeepgramConfig, DeepgramSttProvider, Endpointing};
use std::{env, num::NonZeroU64};
use tracing_subscriber::{
    filter::{LevelFilter, Targets},
    fmt,
    prelude::*,
};

pub(super) fn open() -> Result<DeepgramSttProvider, ChannelError> {
    let mut config = DeepgramConfig::new(env::var("DEEPGRAM_API_KEY")?);
    config.model = env::var("DEEPGRAM_MODEL").unwrap_or_else(|_| "nova-3".into());
    config.language = env::var("STT_LANGUAGE").unwrap_or_else(|_| "fr".into());
    if config.is_flux() {
        configure_flux(&mut config)?;
    } else {
        configure_nova(&mut config)?;
    }
    if env::var("DEEPGRAM_TRACE_ENDPOINTS").as_deref() == Ok("1") {
        tracing_subscriber::registry()
            .with(
                Targets::new()
                    .with_target("roomkit_providers_deepgram::endpoint", LevelFilter::DEBUG),
            )
            .with(
                fmt::layer()
                    .with_writer(std::io::stderr)
                    .without_time()
                    .with_target(false)
                    .with_level(false),
            )
            .try_init()?;
    }
    DeepgramSttProvider::new(config)
}

fn configure_flux(config: &mut DeepgramConfig) -> Result<(), ChannelError> {
    let threshold = match env::var("DEEPGRAM_EOT_THRESHOLD") {
        Ok(value) => value
            .parse()
            .map_err(|_| "DEEPGRAM_EOT_THRESHOLD expects a number from 0.5 to 1.0")?,
        Err(env::VarError::NotPresent) => 0.7,
        Err(error) => return Err(error.into()),
    };
    let timeout = milliseconds("DEEPGRAM_EOT_TIMEOUT_MS", 5000)?;
    config.eot_threshold = Some(threshold);
    config.eot_timeout_ms = Some(timeout);
    println!(
        "Deepgram | {} | end-of-turn threshold {threshold} | maximum silence {timeout} ms",
        config.model
    );
    Ok(())
}

fn configure_nova(config: &mut DeepgramConfig) -> Result<(), ChannelError> {
    let silence = milliseconds("DEEPGRAM_ENDPOINTING_MS", 600)?;
    let word_gap = milliseconds("DEEPGRAM_UTTERANCE_END_MS", 1200)?;
    if !(1000..=5000).contains(&word_gap) {
        return Err(
            "DEEPGRAM_UTTERANCE_END_MS must be between 1000 and 5000 for hosted Deepgram".into(),
        );
    }
    config.endpointing = Endpointing::Milliseconds(silence);
    config.utterance_end_ms = Some(word_gap);
    println!(
        "Deepgram | {} | endpointing {silence} ms | utterance end {word_gap} ms",
        config.model
    );
    Ok(())
}

fn milliseconds(name: &str, default: u64) -> Result<u64, ChannelError> {
    match env::var(name) {
        Ok(value) => value
            .parse::<NonZeroU64>()
            .map(NonZeroU64::get)
            .map_err(|_| format!("{name} expects a positive number of milliseconds").into()),
        Err(env::VarError::NotPresent) => Ok(default),
        Err(error) => Err(error.into()),
    }
}

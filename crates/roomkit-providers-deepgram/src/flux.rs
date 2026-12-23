//! Deepgram's turn-based v2 streaming protocol.
use super::{DeepgramConfig, DeepgramInputError, audio::Pcm};
use roomkit::{ChannelError, voice::TranscriptionResult};
use serde_json::Value;
use url::Url;

pub(super) fn validate(config: &DeepgramConfig) -> Result<(), ChannelError> {
    if config
        .eot_threshold
        .is_some_and(|p| !(0.5..=1.0).contains(&p))
    {
        return Err("Deepgram Flux eot_threshold must be between 0.5 and 1.0".into());
    }
    if config
        .eot_timeout_ms
        .is_some_and(|ms| !(500..=60_000).contains(&ms))
    {
        return Err("Deepgram Flux eot_timeout_ms must be between 500 and 60000".into());
    }
    if config.diarize || config.diarize_model.is_some() || config.multichannel {
        return Err("Deepgram Flux requires mono audio without diarization".into());
    }
    Ok(())
}

pub(super) fn stream_url(
    config: &DeepgramConfig,
    base: &Url,
    language: Option<&str>,
    pcm: Pcm,
) -> Result<Url, ChannelError> {
    if pcm.channels != 1 || !matches!(pcm.rate, 8000 | 16000 | 24000 | 44100 | 48000) {
        return Err(DeepgramInputError(
            "Deepgram Flux requires mono PCM at 8000, 16000, 24000, 44100 or 48000 Hz",
        )
        .into());
    }
    let mut url = base.clone();
    let mut pairs = url.query_pairs_mut();
    pairs
        .append_pair("model", &config.model)
        .append_pair("encoding", "linear16")
        .append_pair("sample_rate", &pcm.rate.to_string());
    let hint = language
        .filter(|s| !s.is_empty())
        .unwrap_or(&config.language);
    if config.flux_family() == "flux-general-multi" && !hint.is_empty() {
        pairs.append_pair("language_hint", hint);
    }
    if let Some(threshold) = config.eot_threshold {
        pairs.append_pair("eot_threshold", &threshold.to_string());
    }
    if let Some(ms) = config.eot_timeout_ms {
        pairs.append_pair("eot_timeout_ms", &ms.to_string());
    }
    for (key, enabled) in [
        ("mip_opt_out", config.mip_opt_out),
        ("numerals", config.numerals),
        ("profanity_filter", config.profanity_filter),
    ] {
        if enabled {
            pairs.append_pair(key, "true");
        }
    }
    if let Some(tag) = &config.tag {
        pairs.append_pair("tag", tag);
    }
    for (key, values) in [("keyterm", &config.keyterm), ("redact", &config.redact)] {
        for value in values {
            pairs.append_pair(key, value);
        }
    }
    drop(pairs);
    Ok(url)
}

pub(super) fn turn(message: &Value) -> Result<Option<TranscriptionResult>, ChannelError> {
    let (start, end) = match message["event"].as_str() {
        Some("StartOfTurn") => (true, false),
        Some("Update") => (false, false),
        Some("EndOfTurn") => (false, true),
        _ => return Ok(None),
    };
    let text = message["transcript"]
        .as_str()
        .ok_or("Deepgram Flux TurnInfo is missing its transcript")?;
    // Updates revise the whole turn. Only the confirmed boundary commits words.
    let mut result = TranscriptionResult::new(text);
    result.is_speech_start = start;
    result.is_speech_end = end;
    result.is_final = end;
    result.language = message["languages"]
        .as_array()
        .and_then(|langs| langs.first())
        .and_then(Value::as_str)
        .map(str::to_owned);
    if let Some(words) = message["words"].as_array() {
        result.words = words
            .iter()
            .filter_map(|word| word.as_object().cloned())
            .collect();
    }
    if end {
        tracing::debug!(
            target: "roomkit_providers_deepgram::endpoint",
            signal = "EndOfTurn",
            trigger = message["trigger"].as_str(),
            end_of_turn_confidence = message["end_of_turn_confidence"].as_f64(),
            "Deepgram endpoint"
        );
    }
    Ok(Some(result))
}

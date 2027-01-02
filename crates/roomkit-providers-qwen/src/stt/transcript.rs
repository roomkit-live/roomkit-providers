//! Read the sentences of both recognition services.
use super::NAME;
use crate::{Result, service::unreadable};
use roomkit::voice::{SpeakerSegment, TranscriptionResult};
use serde_json::Value;

/// The sentence a stream reports, or nothing for a sign of life.
///
/// `labelled` tells whether the service can name the languages of the call.
pub(super) fn sentence(
    payload: &Value,
    diarize: bool,
    labelled: bool,
) -> Option<TranscriptionResult> {
    let sentence = payload.pointer("/output/sentence")?;
    let set = |name: &str| sentence.get(name).and_then(Value::as_bool) == Some(true);
    if set("heartbeat") {
        return None;
    }
    let mut result = TranscriptionResult::new(text(sentence));
    result.is_final = set("sentence_end");
    result.is_speech_end = result.is_final;
    result.is_speech_start = set("sentence_begin") && !result.is_final;
    if !result.is_final && !result.is_speech_start && result.text.is_empty() {
        return None;
    }
    result.words = words(sentence);
    if result.is_final {
        result.language = sentence
            .get("language")
            .and_then(Value::as_str)
            .filter(|code| labelled && !matches!(*code, "" | "unknown"))
            .map(str::to_owned);
        if diarize {
            result.segments = segment(sentence).into_iter().collect();
        }
    }
    Some(result)
}

/// A whole recording.
pub(super) fn recording(answer: &Value, diarize: bool) -> Result<TranscriptionResult> {
    let text = answer
        .get("text")
        .and_then(Value::as_str)
        .ok_or_else(|| unreadable(NAME))?;
    let mut result = TranscriptionResult::new(text.trim());
    if diarize {
        let sentences = answer.get("sentences").and_then(Value::as_array);
        result.segments = sentences
            .into_iter()
            .flatten()
            .filter_map(segment)
            .collect();
    }
    // The service numbers `sentence` after the latest one and fills it with the
    // whole recording. Words that cover a part of the text only would mislead.
    if let Some(whole) = answer
        .get("sentence")
        .filter(|sentence| self::text(sentence) == result.text)
    {
        result.words = words(whole);
    }
    Ok(result)
}

fn text(sentence: &Value) -> &str {
    let text = sentence.get("text").and_then(Value::as_str);
    text.unwrap_or_default().trim()
}

fn words(sentence: &Value) -> Vec<roomkit::model::Metadata> {
    let words = sentence.get("words").and_then(Value::as_array);
    let words = words.into_iter().flatten();
    words.filter_map(|word| word.as_object().cloned()).collect()
}

fn segment(sentence: &Value) -> Option<SpeakerSegment> {
    let text = text(sentence);
    if text.is_empty() {
        return None;
    }
    // A stream labels speakers with text, a recording with numbers.
    let speaker = match sentence.get("speaker_id") {
        Some(Value::String(label)) if !label.trim().is_empty() => Some(label.trim().to_owned()),
        Some(Value::Number(label)) => Some(label.to_string()),
        _ => None,
    };
    let time = |name: &str| sentence.get(name).and_then(Value::as_i64);
    Some(SpeakerSegment {
        start_ms: time("begin_time"),
        end_ms: time("end_time"),
        ..SpeakerSegment::new(speaker, text)
    })
}

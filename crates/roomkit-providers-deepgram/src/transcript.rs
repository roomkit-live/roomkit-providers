//! Decode only what the recognizer reported, including per-word language and speakers.
use roomkit::voice::{SpeakerSegment, TranscriptionResult};
use serde_json::Value;

fn language(alt: &Value, channel: &Value, words: &[Value]) -> Option<String> {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for word in words {
        if let Some(code) = word
            .get("language")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            if let Some(entry) = counts.iter_mut().find(|(label, _)| *label == code) {
                entry.1 += 1;
            } else {
                counts.push((code, 1));
            }
        }
    }
    counts
        .into_iter()
        .rev()
        .max_by_key(|(_, n)| *n)
        .map(|(code, _)| code)
        .or_else(|| {
            alt["languages"].as_array()?.iter().find_map(|v| {
                v.as_str()
                    .or_else(|| v["language"].as_str())
                    .filter(|s| !s.is_empty())
            })
        })
        .or_else(|| {
            channel["detected_language"]
                .as_str()
                .filter(|s| !s.is_empty())
        })
        .map(str::to_owned)
}

fn speaker(value: &Value) -> Option<String> {
    let raw = match value {
        Value::String(s) => s.trim().to_owned(),
        Value::Number(n) => n.to_string(),
        Value::Array(_) | Value::Object(_) | Value::Null | Value::Bool(_) => return None,
    };
    if raw.is_empty()
        || ["unknown", "uu", "pending"]
            .iter()
            .any(|s| raw.eq_ignore_ascii_case(s))
    {
        return None;
    }
    if let Some((prefix, suffix)) = raw.split_at_checked("speaker".len())
        && prefix.eq_ignore_ascii_case("speaker")
    {
        let label = suffix.trim_start_matches(|c: char| c.is_whitespace() || "_:#-".contains(c));
        if !label.is_empty() && (label != suffix || label.starts_with(char::is_numeric)) {
            return Some(label.to_owned());
        }
    }
    Some(raw)
}

fn milliseconds(v: &Value) -> Option<i64> {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the wire gives seconds, RoomKit exposes rounded milliseconds"
    )]
    v.as_f64().map(|s| (s * 1000.0).round_ties_even() as i64)
}

fn segments(words: &[Value], text: &str) -> Vec<SpeakerSegment> {
    if words.is_empty() && !text.is_empty() {
        return vec![SpeakerSegment::new(None, text)];
    }
    let mut result = Vec::<SpeakerSegment>::new();
    for word in words {
        let speaker = speaker(&word["speaker"]);
        let token = word["punctuated_word"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| word["word"].as_str())
            .unwrap_or("");
        let end = milliseconds(&word["end"]);
        if let Some(last) = result.last_mut().filter(|s| s.speaker == speaker) {
            last.text.push(' ');
            last.text.push_str(token);
            last.end_ms = end;
        } else {
            let mut segment = SpeakerSegment::new(speaker, token);
            segment.start_ms = milliseconds(&word["start"]);
            segment.end_ms = end;
            result.push(segment);
        }
    }
    result
}

pub(crate) fn read(
    channel: &Value,
    is_final: bool,
    batch: bool,
    diarize: bool,
) -> Option<TranscriptionResult> {
    let alt = channel["alternatives"].as_array()?.first()?;
    let text = alt["transcript"].as_str()?;
    if !batch && text.is_empty() {
        return None;
    }
    let text = if batch { text.trim() } else { text };
    let mut result = TranscriptionResult::new(text);
    result.is_final = is_final;
    result.confidence = alt["confidence"].as_f64();
    let words = alt["words"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    result.language = language(alt, channel, words);
    if !batch {
        result.words = words
            .iter()
            .filter_map(|w| w.as_object().cloned())
            .collect();
    }
    if is_final && diarize {
        result.segments = segments(words, text);
    }
    Some(result)
}

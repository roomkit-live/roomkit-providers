//! Translate Voxtral responses into RoomKit's per-speaker turns.
use super::{Result, TranscriptionResult};
use roomkit::voice::SpeakerSegment;
use serde_json::Value;

pub(super) fn label(value: &Value) -> Result<Option<String>> {
    let name = match value {
        Value::Null => return Ok(None),
        Value::Number(n) if n.is_i64() || n.is_u64() => return Ok(Some(n.to_string())),
        Value::String(s) => s.trim(),
        Value::Bool(_) | Value::Array(_) | Value::Object(_) | Value::Number(_) => {
            return Err("invalid Voxtral speaker ID".into());
        }
    };
    if name.is_empty()
        || ["unknown", "uu", "pending"]
            .iter()
            .any(|x| name.eq_ignore_ascii_case(x))
    {
        return Ok(None);
    }
    if let Some((prefix, suffix)) = name.split_at_checked(7)
        && prefix.eq_ignore_ascii_case("speaker")
    {
        let stripped = suffix
            .trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '_' | ':' | '#' | '-'));
        if !stripped.is_empty()
            && (suffix != stripped || suffix.starts_with(|c: char| c.is_ascii_digit()))
        {
            return Ok(Some(stripped.into()));
        }
    }
    Ok(Some(name.into()))
}

fn millis(value: &Value) -> Result<Option<i64>> {
    if value.is_null() {
        return Ok(None);
    }
    let ms = (value.as_f64().ok_or("invalid Voxtral segment time")? * 1000.).round_ties_even();
    if !(-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&ms) {
        return Err("Voxtral segment time out of range".into());
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "milliseconds are rounded and range checked"
    )]
    Ok(Some(ms as i64))
}

pub(super) fn text(event: &Value) -> Result<&str> {
    match event.get("text") {
        None | Some(Value::Null) => Ok(""),
        Some(Value::String(s)) => Ok(s),
        _ => Err("invalid Voxtral transcript".into()),
    }
}

pub(super) fn recording(reply: &Value, diarize: bool) -> Result<TranscriptionResult> {
    if !reply.is_object() || (reply.get("text").is_none() && reply.get("segments").is_none()) {
        return Err("missing Voxtral transcript".into());
    }
    let mut result = TranscriptionResult::new(text(reply)?.trim());
    result.language = reply["language"]
        .as_str()
        .filter(|x| !x.is_empty())
        .map(str::to_owned);
    if diarize {
        if !reply["segments"].is_null() {
            for item in reply["segments"]
                .as_array()
                .ok_or("invalid Voxtral segments")?
            {
                append(&mut result.segments, item)?;
            }
        }
        if result.segments.is_empty() && !result.text.is_empty() {
            result
                .segments
                .push(SpeakerSegment::new(None, result.text.clone()));
        }
    }
    Ok(result)
}

fn append(runs: &mut Vec<SpeakerSegment>, item: &Value) -> Result<()> {
    if !item.is_object() {
        return Err("invalid Voxtral segment".into());
    }
    let part = SpeakerSegment {
        speaker: label(&item["speaker_id"])?,
        text: text(item)?.trim().into(),
        start_ms: millis(&item["start"])?,
        end_ms: millis(&item["end"])?,
    };
    if part.text.is_empty() {
        return Ok(());
    }
    if let Some(previous) = runs.last_mut().filter(|s| s.speaker == part.speaker) {
        previous.text.push(' ');
        previous.text.push_str(&part.text);
        previous.end_ms = part.end_ms.or(previous.end_ms);
    } else {
        runs.push(part);
    }
    Ok(())
}

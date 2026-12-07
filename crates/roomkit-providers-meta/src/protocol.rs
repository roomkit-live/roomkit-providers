//! Track overlapping turns. The speaker event labels the oldest turn still speaking.
use roomkit::{
    ChannelError,
    voice::{SpeakerSegment, TranscriptionResult},
};
use serde_json::Value;
use std::collections::VecDeque;
fn trim_prefix(label: &str) -> &str {
    let Some((prefix, rest)) = label.split_at_checked(7) else {
        return label;
    };
    if !prefix.eq_ignore_ascii_case("speaker") {
        return label;
    }
    let trimmed =
        rest.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '_' | ':' | '#' | '-'));
    if !trimmed.is_empty()
        && (trimmed.len() < rest.len() || rest.starts_with(|c: char| c.is_ascii_digit()))
    {
        trimmed
    } else {
        label
    }
}
pub(super) fn label(value: &Value) -> Result<Option<String>, ChannelError> {
    Ok(match value {
        Value::Null => None,
        Value::String(s)
            if s.trim().is_empty()
                || ["unknown", "UU", "PENDING"]
                    .iter()
                    .any(|u| s.trim().eq_ignore_ascii_case(u)) =>
        {
            None
        }
        Value::String(s) => Some(trim_prefix(s.trim()).into()),
        Value::Number(n) if n.is_i64() || n.is_u64() => Some(n.to_string()),
        Value::Array(_) | Value::Object(_) | Value::Bool(_) | Value::Number(_) => {
            return Err("Meta sent an invalid speaker label".into());
        }
    })
}
pub(super) fn offset(value: &Value) -> Result<Option<i64>, ChannelError> {
    if value.is_null() {
        Ok(None)
    } else {
        Ok(Some(
            value.as_i64().ok_or("Meta sent an invalid turn offset")?,
        ))
    }
}
pub(super) fn transcript(value: &Value) -> Result<&str, ChannelError> {
    if value.is_null() {
        Ok("")
    } else {
        Ok(value
            .as_str()
            .ok_or("Meta sent a non-text transcript")?
            .trim())
    }
}
struct Turn {
    id: Value,
    segment: SpeakerSegment,
    ended: bool,
}
#[derive(Default)]
pub(super) struct Turns(VecDeque<Turn>);
impl Turns {
    pub(super) fn read(
        &mut self,
        msg: &Value,
        diarized: bool,
    ) -> Result<Option<TranscriptionResult>, ChannelError> {
        let kind = msg["type"]
            .as_str()
            .ok_or("Meta sent an event without a type")?;
        if kind == "error" {
            return Err(super::MetaSttError::response(
                "Meta refused the transcription request",
                msg,
                None,
            ));
        }
        if diarized {
            match kind {
                "speechStart" => {
                    if self.0.len() >= 256 {
                        return Err("Meta left too many diarization turns open".into());
                    }
                    self.0.push_back(Turn {
                        id: msg["turnId"].clone(),
                        segment: SpeakerSegment {
                            start_ms: offset(&msg["audioProcessedMs"])?,
                            ..SpeakerSegment::new(None, "")
                        },
                        ended: false,
                    });
                }
                "speaker" => {
                    if let Some(t) = self.0.iter_mut().find(|t| !t.ended) {
                        t.segment.speaker = label(&msg["label"])?;
                    }
                }
                "speechEnd" => {
                    if let Some(t) = self.0.iter_mut().find(|t| t.id == msg["turnId"]) {
                        t.ended = true;
                        t.segment.end_ms = offset(&msg["audioProcessedMs"])?;
                    }
                }
                _ => {}
            }
        }
        if kind == "speechStart" {
            return Ok(Some(TranscriptionResult {
                is_final: false,
                is_speech_start: true,
                ..TranscriptionResult::new("")
            }));
        }
        if !matches!(kind, "transcript" | "speechComplete") {
            return Ok(None);
        }
        let text = transcript(&msg["transcript"])?;
        let final_ = kind == "speechComplete" || msg["final"] == true;
        let mut r = TranscriptionResult {
            is_final: final_,
            is_speech_end: final_,
            ..TranscriptionResult::new(text)
        };
        if diarized && final_ {
            let marks = if kind == "speechComplete" {
                let i = self
                    .0
                    .iter()
                    .position(|t| t.id == msg["turnId"])
                    .unwrap_or(0);
                self.0.remove(i)
            } else {
                None
            };
            let mut segment = marks.map_or_else(|| SpeakerSegment::new(None, ""), |t| t.segment);
            text.clone_into(&mut segment.text);
            r.segments.push(segment);
        }
        Ok((!text.is_empty()).then_some(r))
    }
}

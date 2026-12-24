//! Parse Interactions responses and preserve both word and speaker timing.
use super::{Result, failed};
use roomkit::voice::SpeakerSegment;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

/// A transcription with its original speaker turns and optional word timing.
#[derive(Debug, Deserialize, Serialize)]
pub struct Transcript {
    /// Language code, empty when not available.
    #[serde(default)]
    pub language: String,
    /// Turns in order of appearance.
    pub segments: Vec<TranscriptSegment>,
    /// Timed words from the dedicated recognizer.
    #[serde(skip_deserializing)]
    pub words: Vec<TranscriptWord>,
}
/// A human-readable speaker turn.
#[derive(Debug, Deserialize, Serialize, Default)]
#[serde(default)]
pub struct TranscriptSegment {
    /// Speaker name or ordinal.
    pub speaker: String,
    /// Start as minutes and seconds, when known.
    pub start: String,
    /// End as minutes and seconds, when known.
    pub end: String,
    /// Spoken text.
    pub text: String,
}
/// A word annotated by the recognizer.
#[derive(Debug, Serialize)]
pub struct TranscriptWord {
    /// Recognized text.
    pub text: String,
    /// Start time in seconds.
    pub start: f64,
    /// End time in seconds.
    pub end: f64,
    /// Speaker name if attributed.
    pub speaker: Option<String>,
}
fn items(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}
fn outputs(value: &Value) -> impl Iterator<Item = &Value> {
    items(&value["steps"])
        .flat_map(|step| items(&step["content"]))
        .chain(items(&value["outputs"]))
}
fn seconds(value: &Value) -> Result<f64> {
    value
        .as_str()
        .and_then(|s| s.trim_end_matches('s').parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0)
        .ok_or_else(|| failed("invalid Gemini word offset", None))
}
fn words(value: &Value) -> Result<Vec<TranscriptWord>> {
    let mut labels = HashMap::new();
    let mut words: Vec<TranscriptWord> = vec![];
    for annotation in outputs(value).flat_map(|part| items(&part["annotations"])) {
        if annotation["type"] != "word_info" {
            continue;
        }
        let Some(text) = annotation["text"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        let speaker = annotation["speaker"].as_str().map(|id| {
            let next = labels.len() + 1;
            labels
                .entry(id)
                .or_insert_with(|| format!("Speaker {next}"))
                .clone()
        });
        let mut start = seconds(&annotation["start_offset"])?;
        let end = seconds(&annotation["end_offset"])?;
        // A speaker change can move the first timestamp backwards.
        if let Some(last) = words.last().filter(|w| start < w.start) {
            start = last.end.min(end);
        }
        words.push(TranscriptWord {
            speaker,
            text: text.into(),
            start,
            end,
        });
    }
    Ok(words)
}
fn missing() -> roomkit::ChannelError {
    failed("Gemini returned no usable transcript", None)
}
fn mmss(seconds: f64) -> String {
    let whole = Duration::try_from_secs_f64(seconds).map_or(0, |d| d.as_secs());
    format!("{:02}:{:02}", whole / 60, whole % 60)
}
use std::time::Duration;

fn clock(value: &str) -> Option<i64> {
    let seconds = value
        .trim()
        .split(':')
        .try_fold(0.0, |n, part| Some(n * 60.0 + part.parse::<f64>().ok()?))?;
    millis(seconds)
}
fn millis(seconds: f64) -> Option<i64> {
    let duration = Duration::try_from_secs_f64(seconds).ok()?;
    i64::try_from((duration.as_micros() + 500) / 1000).ok()
}

fn label(name: &str) -> Option<String> {
    let trimmed = name.trim();
    let value = trimmed
        .strip_prefix("Speaker ")
        .or_else(|| trimmed.strip_prefix("speaker "))
        .unwrap_or(trimmed)
        .trim();
    (!matches!(
        value.to_lowercase().as_str(),
        "" | "unknown" | "uu" | "pending"
    ))
    .then(|| value.to_string())
}

impl Transcript {
    pub(super) fn parse(value: &Value, dedicated: bool, language: Option<&str>) -> Result<Self> {
        if value.get("status").is_some_and(|s| s != "completed") {
            return Err(missing());
        }
        let text = value["output_text"].as_str().map_or_else(
            || {
                outputs(value)
                    .filter_map(|o| o["text"].as_str())
                    .collect::<String>()
            },
            str::to_owned,
        );
        if !dedicated {
            let mut transcript: Self = serde_json::from_str(&text)
                .map_err(|_| failed("Gemini returned an invalid JSON transcript", None))?;
            transcript.segments.retain(|s| !s.text.trim().is_empty());
            return Ok(transcript);
        }
        let words = words(value)?;
        let mut segments = Vec::new();
        for turn in words.chunk_by(|a, b| a.speaker == b.speaker) {
            let first = turn.first().ok_or_else(missing)?;
            segments.push(TranscriptSegment {
                speaker: first.speaker.clone().unwrap_or_else(|| "Speaker 1".into()),
                start: mmss(first.start),
                end: mmss(turn.last().ok_or_else(missing)?.end),
                text: turn
                    .iter()
                    .map(|w| w.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" "),
            });
        }
        if words.is_empty() && !text.trim().is_empty() {
            segments.push(TranscriptSegment {
                speaker: "Speaker 1".into(),
                text: text.trim().into(),
                ..Default::default()
            });
        }
        Ok(Self {
            language: language.unwrap_or_default().into(),
            words,
            segments,
        })
    }
    /// The spoken words, without speaker labels.
    pub fn plain_text(&self) -> String {
        self.segments
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    }
    /// Speaker turns in the channel's format, with word precision when available.
    pub fn speaker_segments(&self) -> Vec<SpeakerSegment> {
        let mut runs = self.words.chunk_by(|a, b| a.speaker == b.speaker);
        self.segments
            .iter()
            .map(|s| {
                let (speaker, start_ms, end_ms) = if let Some(run) = runs.next() {
                    let first = run.first();
                    (
                        first.and_then(|w| w.speaker.as_deref()).and_then(label),
                        first.and_then(|w| millis(w.start)),
                        run.last().and_then(|w| millis(w.end)),
                    )
                } else {
                    (label(&s.speaker), clock(&s.start), clock(&s.end))
                };
                SpeakerSegment {
                    speaker,
                    start_ms,
                    end_ms,
                    text: s.text.clone(),
                }
            })
            .collect()
    }
}

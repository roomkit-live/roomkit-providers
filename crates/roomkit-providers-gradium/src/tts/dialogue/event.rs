use roomkit::{ChannelError, voice::AudioChunk};
use serde_json::Value;

/// One audio chunk or one timed word in a Gradium dialogue.
#[derive(Debug, Clone)]
pub struct GradiumDialogueEvent {
    /// Key from the cast. Mixed audio has no speaker.
    pub speaker: Option<String>,
    /// Start relative to the beginning of the conversation, in seconds.
    pub start_s: Option<f64>,
    /// End relative to the beginning of the conversation, in seconds.
    pub stop_s: Option<f64>,
    /// PCM16 if this is an audio message.
    pub audio: Option<AudioChunk>,
    /// Word as spoken if this is a text message.
    pub text: Option<String>,
}

fn seconds(value: &Value) -> Result<Option<f64>, ChannelError> {
    if value.is_null() {
        return Ok(None);
    }
    let seconds = value
        .as_f64()
        .filter(|s| s.is_finite() && *s >= 0.0)
        .ok_or("Invalid Gradium timestamp")?;
    Ok(Some(seconds))
}

pub(super) fn decode(
    msg: &Value,
    names: &[&str],
    separate: bool,
    rate: u32,
) -> Result<Option<GradiumDialogueEvent>, ChannelError> {
    let word = match msg["type"].as_str() {
        Some("text") => true,
        Some("audio") => false,
        _ => return Ok(None),
    };
    let speaker = if word || separate {
        let index = msg["stream_id"]
            .as_u64()
            .ok_or("Missing Gradium speaker index")?;
        Some(
            (*names
                .get(usize::try_from(index)?)
                .ok_or("Invalid Gradium speaker index")?)
            .to_owned(),
        )
    } else {
        None
    };
    let start_s = seconds(&msg["start_s"])?;
    let stop_s = seconds(&msg["stop_s"])?;
    if start_s.zip(stop_s).is_some_and(|(a, b)| a > b) {
        return Err("Reversed Gradium timestamps".into());
    }
    let mut event = GradiumDialogueEvent {
        speaker,
        start_s,
        stop_s,
        audio: None,
        text: None,
    };
    if word {
        if start_s.is_none() || stop_s.is_none() {
            return Err("Missing Gradium word times".into());
        }
        event.text = Some(
            msg["text"]
                .as_str()
                .ok_or("Missing Gradium word")?
                .to_owned(),
        );
    } else {
        let data = super::super::pcm(msg)?;
        if data.is_empty() {
            return Ok(None);
        }
        let mut chunk = AudioChunk::new(data);
        chunk.sample_rate = rate;
        if let Some(start) = start_s {
            let duration = std::time::Duration::try_from_secs_f64(start)?;
            chunk.timestamp_ms = Some(i64::try_from((duration.as_micros() + 500) / 1000)?);
        }
        event.audio = Some(chunk);
    }
    Ok(Some(event))
}

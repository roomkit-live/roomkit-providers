//! Non-streamed 3.8 responses include a provenance chunk. Keep the original
//! WAV bytes intact, wrapping only the raw PCM returned by older models.
use super::{LABEL, Result, read};
use base64::{Engine, engine::general_purpose::STANDARD};
use roomkit::{model::AudioContent, voice::AudioChunk};
use roomkit_providers_speech::pcm16_wav;
use serde_json::Value;

pub(super) const RATE: u32 = 24000;

pub(super) fn wav_format(bytes: &[u8]) -> Result<(u32, u16, u32)> {
    let reader =
        hound::WavReader::new(std::io::Cursor::new(bytes)).map_err(|_| "invalid Gemini WAV")?;
    let spec = reader.spec();
    let duration = reader.duration();
    let length = u64::from(duration) * u64::from(spec.channels) * 2;
    let cursor = reader.into_inner();
    if spec.bits_per_sample != 16
        || spec.sample_format != hound::SampleFormat::Int
        || spec.sample_rate == 0
        || duration == 0
        || cursor.position().saturating_add(length) > bytes.len() as u64
    {
        return Err("expected a complete PCM16 WAV".into());
    }
    Ok((spec.sample_rate, spec.channels, duration))
}

pub(super) fn pcm(value: &Value, data: Vec<u8>, rate: u32, channels: u16) -> Result<AudioChunk> {
    let rate = value
        .get("sample_rate")
        .map_or(Some(u64::from(rate)), Value::as_u64)
        .ok_or("invalid rate")?;
    let channels = value
        .get("channels")
        .map_or(Some(u64::from(channels)), Value::as_u64)
        .ok_or("invalid channels")?;
    let mut chunk = AudioChunk::new(data.into());
    chunk.sample_rate = u32::try_from(rate)?;
    chunk.channels = u16::try_from(channels)?;
    if chunk.sample_rate == 0
        || chunk.channels == 0
        || !chunk
            .data
            .len()
            .is_multiple_of(usize::from(chunk.channels) * 2)
    {
        return Err("invalid Gemini PCM frame".into());
    }
    Ok(chunk)
}

pub(super) fn bytes(value: &Value) -> Result<Vec<u8>> {
    let data = value["data"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("missing Gemini audio")?;
    STANDARD
        .decode(data)
        .map_err(|_| "invalid base64 audio".into())
}

fn output(value: &Value) -> Option<&Value> {
    if let Some(out) = value.get("output_audio").filter(|v| v.is_object()) {
        return Some(out);
    }
    value["steps"]
        .as_array()?
        .iter()
        .rev()
        .take_while(|s| s["type"] != "user_input")
        .filter(|s| s["type"] == "model_output")
        .filter_map(|s| s["content"].as_array())
        .flat_map(|content| content.iter().rev())
        .find(|item| item["type"] == "audio")
}

pub(super) async fn clip(response: reqwest::Response, text: &str) -> Result<AudioContent> {
    let response: Value = serde_json::from_slice(&read(response, 64 * 1024 * 1024, LABEL).await?)
        .map_err(|_| "invalid Gemini response")?;
    let audio = output(&response).ok_or("Gemini returned no audio")?;
    let raw = bytes(audio)?;
    let (wav, duration) = if (raw.starts_with(b"RIFF") && raw.get(8..12) == Some(b"WAVE"))
        || matches!(
            audio["mime_type"].as_str(),
            Some("audio/wav" | "audio/x-wav" | "audio/wave")
        ) {
        let (rate, _, samples) = wav_format(&raw)?;
        (raw, f64::from(samples) / f64::from(rate))
    } else {
        let frame = pcm(audio, raw, RATE, 1)?;
        let duration = f64::from(u32::try_from(frame.data.len())?)
            / (2. * f64::from(frame.channels) * f64::from(frame.sample_rate));
        (
            pcm16_wav(&frame.data, frame.sample_rate, frame.channels)?,
            duration,
        )
    };
    let mut content = AudioContent::new(format!("data:audio/wav;base64,{}", STANDARD.encode(wav)))?;
    content.mime_type = "audio/wav".into();
    content.duration_seconds = Some(duration);
    content.transcript = Some(text.into());
    Ok(content)
}

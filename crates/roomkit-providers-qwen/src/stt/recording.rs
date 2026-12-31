//! One request per recording, with the audio inline or at a public address.
use super::{QwenAudioInputError, QwenAudioSTTConfig, mono};
use crate::Result;
use base64::{Engine, engine::general_purpose::STANDARD};
use roomkit::{
    model::AudioContent,
    voice::{AudioChunk, SttAudio},
};
use roomkit_providers_speech::pcm_wav;
use serde_json::{Value, json};

pub(super) const PATH: &str = "api/v1/services/aigc/multimodal-generation/generation";
/// The service's bound on a request that carries its audio.
const INLINE_LIMIT: usize = 10_000_000;

const TOO_LARGE: QwenAudioInputError = QwenAudioInputError(
    "Qwen Audio takes 10 MB of encoded audio per request. Pass a public HTTPS address for a longer recording.",
);
const UNREADABLE: QwenAudioInputError =
    QwenAudioInputError("Qwen Audio expects PCM16, an audio data URI or a public HTTPS address");

pub(super) fn request(
    config: &QwenAudioSTTConfig,
    audio: SttAudio,
    language: Option<&str>,
) -> Result<Value> {
    let (data, format) = match audio {
        SttAudio::Chunk(chunk) => wav(chunk)?,
        SttAudio::Frame(frame) if frame.sample_width == 2 => wav(AudioChunk {
            channels: frame.channels,
            sample_rate: frame.sample_rate,
            ..AudioChunk::new(frame.data)
        })?,
        SttAudio::Frame(_) => return Err(UNREADABLE.into()),
        SttAudio::Content(content) => file(content)?,
    };
    if data.starts_with("data:") && data.len() > INLINE_LIMIT {
        return Err(TOO_LARGE.into());
    }
    let mut messages: Vec<_> = config.context_message().into_iter().collect();
    messages.push(json!({
        "role": "user",
        "content": [{"type": "input_audio", "input_audio": {"data": data}}],
    }));
    Ok(json!({
        "model": config.model,
        "input": {"messages": messages},
        "parameters": config.recording(format, language)?,
    }))
}

fn wav(chunk: AudioChunk) -> Result<(String, &'static str)> {
    let rate = chunk.sample_rate;
    let samples = mono(chunk)?;
    if samples.is_empty() {
        return Err(QwenAudioInputError("Qwen Audio expects a recording with audio").into());
    }
    if samples.len() / 3 * 4 > INLINE_LIMIT {
        return Err(TOO_LARGE.into());
    }
    let encoded = STANDARD.encode(pcm_wav(&samples, rate)?);
    Ok((format!("data:audio/wav;base64,{encoded}"), "wav"))
}

fn file(content: AudioContent) -> Result<(String, &'static str)> {
    let AudioContent { url, mime_type, .. } = content;
    let format = if let Some(inline) = url.strip_prefix("data:") {
        let declared = inline.split([';', ',']).next().unwrap_or_default();
        named(if declared.is_empty() {
            &mime_type
        } else {
            declared
        })
    } else if let Ok(address) = reqwest::Url::parse(&url)
        && address.scheme() == "https"
    {
        // The type of a remote file is often left at its default.
        let extension = address.path().rsplit_once('.').map(|(_, name)| name);
        extension.and_then(named).or_else(|| named(&mime_type))
    } else {
        None
    };
    Ok((url, format.ok_or(UNREADABLE)?))
}

/// The service's name for a media type or a file extension.
fn named(kind: &str) -> Option<&'static str> {
    let kind = kind.to_ascii_lowercase();
    let subtype = kind.rsplit('/').next().unwrap_or_default();
    Some(match subtype.strip_prefix("x-").unwrap_or(subtype) {
        "wav" | "wave" | "vnd.wave" => "wav",
        "mpeg" | "mp3" => "mp3",
        "m4a" => "m4a",
        "mp4" if kind.starts_with("audio/") => "m4a",
        "mp4" => "mp4",
        "aac" => "aac",
        "amr" => "amr",
        "flac" => "flac",
        "ogg" => "ogg",
        "opus" => "opus",
        "webm" => "webm",
        _ => return None,
    })
}

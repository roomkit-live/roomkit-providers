//! Validate the speaker sample before sending it with every speech request.
use base64::{Engine, engine::general_purpose::STANDARD};
use roomkit::ChannelError;

#[derive(serde::Serialize)]
pub(super) struct SpeakerReference {
    speaker_ref_b64: String,
    speaker_ref_text: String,
}

impl SpeakerReference {
    pub(super) fn new(wav: &[u8], transcript: &str) -> Result<Self, ChannelError> {
        if wav.len() > 12 * 1024 * 1024 || has_samples(wav) != Some(true) {
            return Err("expected a speaker reference WAV with audio, up to 12 MiB".into());
        }
        if transcript.trim().is_empty() {
            return Err("the speaker reference needs its transcript".into());
        }
        Ok(Self {
            speaker_ref_b64: STANDARD.encode(wav),
            speaker_ref_text: transcript.trim().to_owned(),
        })
    }
}

fn has_samples(wav: &[u8]) -> Option<bool> {
    let riff = wav.strip_prefix(b"RIFF")?;
    let (size, body) = riff.split_first_chunk::<4>()?;
    if u32::from_le_bytes(*size) as usize != body.len() {
        return None;
    }
    let mut chunks = body.strip_prefix(b"WAVE")?;
    let mut has_format = false;
    let mut has_data = false;
    while !chunks.is_empty() {
        let (kind, rest) = chunks.split_first_chunk::<4>()?;
        let (size, rest) = rest.split_first_chunk::<4>()?;
        let length = u32::from_le_bytes(*size) as usize;
        let (chunk, rest) = rest.split_at_checked(length)?;
        match kind {
            b"fmt " => has_format = chunk.len() >= 16,
            b"data" => has_data |= has_format && !chunk.is_empty(),
            _ => {}
        }
        chunks = rest.get(length % 2..)?;
    }
    Some(has_data)
}

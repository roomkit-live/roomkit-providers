use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::TryStreamExt;
use roomkit::{ChannelError, model::AudioContent};
/// Collect a mono PCM16 stream into a playable WAV data URL.
///
/// # Errors
/// Propagates stream errors and rejects invalid WAV lengths or rates.
pub async fn collect_wav(
    stream: super::Audio<'_>,
    text: &str,
) -> Result<AudioContent, ChannelError> {
    collect_wav_bounded(stream, text, u32::MAX as usize - 36).await
}

/// Collect a WAV up to the given PCM byte budget.
///
/// # Errors
/// Returns a stream or encoding error, or a size error as soon as the limit is exceeded.
pub async fn collect_wav_bounded(
    mut stream: super::Audio<'_>,
    text: &str,
    max_pcm_bytes: usize,
) -> Result<AudioContent, ChannelError> {
    let mut pcm = Vec::new();
    let mut rate = 0;
    while let Some(chunk) = stream.try_next().await? {
        rate = chunk.sample_rate;
        if chunk.data.len() > max_pcm_bytes.saturating_sub(pcm.len()) {
            return Err(format!("WAV exceeds its {max_pcm_bytes}-byte PCM limit").into());
        }
        pcm.extend_from_slice(&chunk.data);
    }
    let wav = pcm_wav(&pcm, rate)?;
    let mut audio = AudioContent::new(format!("data:audio/wav;base64,{}", STANDARD.encode(wav)))?;
    audio.mime_type = "audio/wav".into();
    audio.transcript = Some(text.to_owned());
    audio.duration_seconds = Some(f64::from(u32::try_from(pcm.len())?) / (2.0 * f64::from(rate)));
    Ok(audio)
}

/// Encode little-endian signed 16-bit mono samples as a WAV file.
/// # Errors
/// Fails on invalid rate, partial samples or oversized clips.
pub fn pcm_wav(pcm: &[u8], rate: u32) -> Result<Vec<u8>, ChannelError> {
    pcm16_wav(pcm, rate, 1)
}

/// Package interleaved mono or stereo PCM16 as a WAV file.
///
/// # Errors
/// Rejects incomplete frames and rates or lengths that cannot fit in a WAV header.
pub fn pcm16_wav(pcm: &[u8], rate: u32, channels: u16) -> Result<Vec<u8>, ChannelError> {
    if !matches!(channels, 1 | 2) || !pcm.len().is_multiple_of(2 * usize::from(channels)) {
        return Err("incomplete PCM16 sample".into());
    }
    let length = u32::try_from(pcm.len())?;
    let riff = length.checked_add(36).ok_or("WAV exceeds 4 GiB")?;
    let bytes_per_sec = rate
        .checked_mul(2 * u32::from(channels))
        .filter(|r| *r > 0)
        .ok_or("invalid native sample rate")?;
    let mut wav = b"RIFF".to_vec();
    wav.extend(riff.to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(channels.to_le_bytes());
    wav.extend(rate.to_le_bytes());
    wav.extend(bytes_per_sec.to_le_bytes());
    wav.extend((channels * 2).to_le_bytes());
    wav.extend(16u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend(length.to_le_bytes());
    wav.extend_from_slice(pcm);
    Ok(wav)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{StreamExt, stream};
    use roomkit::voice::AudioChunk;

    #[tokio::test]
    async fn rejects_the_frame_over_budget_without_reading_to_the_end() {
        let chunks = [2, 2].map(|n| Ok(AudioChunk::new(vec![0; n].into())));
        let frames = stream::iter(chunks).chain(stream::poll_fn(|_| panic!("read past limit")));
        let error = collect_wav_bounded(frames.boxed(), "hello", 3)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("3-byte PCM limit"));
    }
}

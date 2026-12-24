//! Stateless linear conversion for providers that receive independent PCM chunks.
use bytes::Bytes;
use roomkit::{ChannelError, voice::AudioChunk};

/// Convert complete mono or stereo PCM16 samples using linear interpolation.
///
/// # Errors
/// Rejects malformed PCM, invalid sample rates or more than `limit` bytes of output.
pub fn linear_mono_pcm16(
    chunk: AudioChunk,
    rate: u32,
    limit: usize,
) -> Result<Bytes, ChannelError> {
    if !matches!(chunk.format.as_str(), "pcm" | "pcm_s16le")
        || !matches!(chunk.channels, 1 | 2)
        || rate == 0
        || chunk.sample_rate == 0
        || !chunk
            .data
            .len()
            .is_multiple_of(2 * usize::from(chunk.channels))
    {
        return Err("expected complete PCM16 frames and nonzero sample rates".into());
    }
    let frames = chunk.data.len() / (2 * usize::from(chunk.channels));
    let length = usize::try_from(
        u64::try_from(frames)?
            .checked_mul(u64::from(rate))
            .ok_or("PCM frame too large")?
            / u64::from(chunk.sample_rate),
    )?;
    if length > limit / 2 {
        return Err("converted PCM exceeds output limit".into());
    }
    if chunk.sample_rate == rate && chunk.channels == 1 {
        return Ok(chunk.data);
    }
    let samples = chunk.data.as_chunks::<2>().0;
    let channels = usize::from(chunk.channels);
    let sample = |index: usize| -> Result<i16, ChannelError> {
        let n = index * channels;
        let first = i16::from_le_bytes(*samples.get(n).ok_or("incomplete PCM16 frame")?);
        if channels == 1 {
            Ok(first)
        } else {
            let second = i16::from_le_bytes(*samples.get(n + 1).ok_or("incomplete PCM16 frame")?);
            // Python's stereo downmix rounds the mean towards negative infinity.
            Ok((first & second) + ((first ^ second) >> 1))
        }
    };
    let mut pcm = Vec::with_capacity(length * 2);
    let last = (samples.len() / channels).saturating_sub(1);
    for i in 0..length {
        let position = u64::try_from(i)? * u64::try_from(last)?;
        let divisor = u64::try_from(length.saturating_sub(1).max(1))?;
        let index = usize::try_from(position / divisor)?;
        let a = i64::from(sample(index)?);
        let b = i64::from(sample((index + 1).min(last))?);
        let offset = i64::try_from(position % divisor)?;
        let scale = i64::try_from(divisor)?;
        let mixed = i16::try_from((a * (scale - offset) + b * offset) / scale)?;
        pcm.extend_from_slice(&mixed.to_le_bytes());
    }
    Ok(pcm.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_downmix_interpolation_and_byte_budget() {
        let chunk = AudioChunk {
            channels: 2,
            sample_rate: 8000,
            ..AudioChunk::new(
                [i16::MIN, i16::MAX, 2, 4]
                    .iter()
                    .flat_map(|s| s.to_le_bytes())
                    .collect::<Vec<_>>()
                    .into(),
            )
        };
        let output = linear_mono_pcm16(chunk.clone(), 16000, 8).unwrap();
        assert_eq!(output.as_ref(), &[255, 255, 0, 0, 1, 0, 3, 0]);
        assert!(linear_mono_pcm16(chunk, 16000, 7).is_err());
    }
}

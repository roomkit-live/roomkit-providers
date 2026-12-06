use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::TryStreamExt;
use roomkit::{ChannelError, model::AudioContent};
/// Collect a mono PCM16 stream into a playable WAV data URL.
///
/// # Errors
/// Propagates stream errors and rejects invalid WAV lengths or rates.
pub async fn collect_wav(
    mut stream: super::Audio<'_>,
    text: &str,
) -> Result<AudioContent, ChannelError> {
    let mut pcm = Vec::new();
    let mut rate = 0;
    while let Some(chunk) = stream.try_next().await? {
        rate = chunk.sample_rate;
        pcm.extend_from_slice(&chunk.data);
    }
    let length = u32::try_from(pcm.len())?;
    let riff = length.checked_add(36).ok_or("WAV exceeds 4 GiB")?;
    let bytes_per_sec = rate
        .checked_mul(2)
        .filter(|r| *r > 0)
        .ok_or("invalid native sample rate")?;
    let mut wav = b"RIFF".to_vec();
    wav.extend(riff.to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(rate.to_le_bytes());
    wav.extend(bytes_per_sec.to_le_bytes());
    wav.extend(2u16.to_le_bytes());
    wav.extend(16u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend(length.to_le_bytes());
    wav.extend(pcm);
    let mut audio = AudioContent::new(format!("data:audio/wav;base64,{}", STANDARD.encode(wav)))?;
    audio.mime_type = "audio/wav".into();
    audio.transcript = Some(text.to_owned());
    audio.duration_seconds = Some(f64::from(length) / f64::from(bytes_per_sec));
    Ok(audio)
}

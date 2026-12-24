//! PCM16 and inline WAV input. The wire always carries 16 kHz mono.
use crate::{Result, RimeInputError};
use bytes::Bytes;
use roomkit::voice::{AudioChunk, SttAudio};
use roomkit_ai::image::{ParseDataUriOptions, parse_data_uri};
use std::io::Cursor;

pub(super) const LIMIT: usize = 16 * 1024 * 1024;
const RATE: u32 = 16_000;
const INVALID: RimeInputError = RimeInputError("Rime expects complete mono or stereo PCM16 frames");
const TOO_LONG: RimeInputError = RimeInputError("Rime utterance exceeds 16 MiB of converted PCM");
const BAD_WAV: RimeInputError = RimeInputError("Rime expects an inline PCM16 WAV recording");

pub(super) fn recording(audio: SttAudio) -> Result<AudioChunk> {
    match audio {
        SttAudio::Chunk(chunk) => Ok(chunk),
        SttAudio::Frame(frame) if frame.sample_width == 2 => Ok(AudioChunk {
            channels: frame.channels,
            sample_rate: frame.sample_rate,
            ..AudioChunk::new(frame.data)
        }),
        SttAudio::Frame(_) => Err(INVALID.into()),
        SttAudio::Content(content) => wav(&content.url, content.mime_type),
    }
}

fn wav(uri: &str, fallback: String) -> Result<AudioChunk> {
    // Bound even malformed base64 before allocating a decoded recording.
    if !uri.starts_with("data:") || uri.len() > 12 * LIMIT {
        return Err(BAD_WAV.into());
    }
    let (mime, data) = parse_data_uri(
        uri,
        ParseDataUriOptions {
            fallback_mime: Some(fallback),
        },
    )
    .map_err(|_| BAD_WAV)?;
    if !matches!(
        mime.as_str(),
        "audio/wav" | "audio/x-wav" | "audio/wave" | "audio/vnd.wave"
    ) {
        return Err(BAD_WAV.into());
    }
    let mut reader = hound::WavReader::new(Cursor::new(data)).map_err(|_| BAD_WAV)?;
    let spec = reader.spec();
    if spec.sample_format != hound::SampleFormat::Int || spec.bits_per_sample != 16 {
        return Err(INVALID.into());
    }
    output_frames(
        reader.len() as usize,
        spec.channels,
        spec.sample_rate,
        LIMIT,
    )?;
    let mut pcm = Vec::new();
    for sample in reader.samples::<i16>() {
        pcm.extend_from_slice(&sample.map_err(|_| BAD_WAV)?.to_le_bytes());
    }
    Ok(AudioChunk {
        channels: spec.channels,
        sample_rate: spec.sample_rate,
        ..AudioChunk::new(pcm.into())
    })
}

fn output_frames(samples: usize, channels: u16, rate: u32, remaining: usize) -> Result<usize> {
    if !matches!(channels, 1 | 2) || rate == 0 || !samples.is_multiple_of(usize::from(channels)) {
        return Err(INVALID.into());
    }
    let frames = samples / usize::from(channels);
    let output = u64::try_from(frames)?
        .checked_mul(u64::from(RATE))
        .ok_or(TOO_LONG)?
        / u64::from(rate);
    if output > u64::try_from(remaining / 2)? {
        return Err(TOO_LONG.into());
    }
    Ok(usize::try_from(output)?)
}

pub(super) fn convert(chunk: AudioChunk, remaining: usize) -> Result<Bytes> {
    if !matches!(chunk.format.as_str(), "pcm" | "pcm_s16le") || !chunk.data.len().is_multiple_of(2)
    {
        return Err(INVALID.into());
    }
    output_frames(
        chunk.data.len() / 2,
        chunk.channels,
        chunk.sample_rate,
        remaining,
    )?;
    roomkit_providers_speech::linear_mono_pcm16(chunk, RATE, remaining)
}

//! Feed 80 ms PCM blocks even when the capture device or a file uses other sizes.
use super::{stt::Audio, wire};
use bytes::{Bytes, BytesMut};
use futures_util::{
    StreamExt, TryStreamExt,
    stream::{self, BoxStream},
};
use roomkit::{ChannelError, voice::AudioChunk};

pub(super) type Packets<'a> = BoxStream<'a, Result<Bytes, ChannelError>>;

/// Invalid audio supplied to the recognizer, before any service response.
#[derive(Debug)]
pub struct GradiumInputError;

impl std::fmt::Display for GradiumInputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Gradium STT requires mono PCM16 with one supported sample rate per stream")
    }
}

impl std::error::Error for GradiumInputError {}

fn validate(chunk: &AudioChunk, rate: u32) -> Result<(), ChannelError> {
    if !wire::pcm_rate(rate)
        || chunk.sample_rate != rate
        || chunk.channels != 1
        || !matches!(chunk.format.as_str(), "pcm" | "pcm_s16le")
        || !chunk.data.len().is_multiple_of(2)
    {
        return Err(GradiumInputError.into());
    }
    Ok(())
}

/// Keep whole input chunks, including the one that crosses the threshold.
/// A finite recording may finish before the desired buffer is full.
pub(super) async fn first_audio(
    input: &mut Audio<'_>,
    buffer_ms: u32,
) -> Result<Option<AudioChunk>, ChannelError> {
    let mut first = loop {
        match input.try_next().await? {
            Some(c) if !c.data.is_empty() => break c,
            Some(c) if !c.is_final => {}
            _ => return Ok(None),
        }
    };
    validate(&first, first.sample_rate)?;
    let samples = (u64::from(buffer_ms) * u64::from(first.sample_rate)).div_ceil(1000);
    if first.is_final || (first.data.len() / 2) as u64 >= samples {
        return Ok(Some(first));
    }
    let mut data = BytesMut::from(first.data.as_ref());
    while ((data.len() / 2) as u64) < samples {
        let Some(chunk) = input.try_next().await? else {
            first.is_final = true;
            break;
        };
        if !chunk.data.is_empty() {
            validate(&chunk, first.sample_rate)?;
            data.extend_from_slice(&chunk.data);
        }
        if chunk.is_final {
            first.is_final = true;
            break;
        }
    }
    first.data = data.freeze();
    Ok(Some(first))
}

pub(super) fn packets(first: AudioChunk, input: Audio<'_>) -> Packets<'_> {
    let size = (first.sample_rate * 80 / 1000) as usize * 2;
    let state = Pcm {
        input,
        size,
        rate: first.sample_rate,
        remainder: first.data,
        ended: first.is_final,
    };
    stream::try_unfold(state, Pcm::next).boxed()
}

struct Pcm<'a> {
    input: Audio<'a>,
    size: usize,
    rate: u32,
    remainder: Bytes,
    ended: bool,
}

impl Pcm<'_> {
    async fn next(mut self) -> Result<Option<(Bytes, Self)>, ChannelError> {
        let mut block = BytesMut::new();
        loop {
            if block.is_empty() && self.remainder.len() >= self.size {
                return Ok(Some((self.remainder.split_to(self.size), self)));
            }
            let take = self.remainder.len().min(self.size - block.len());
            block.extend_from_slice(&self.remainder.split_to(take));
            if block.len() == self.size || self.ended {
                return Ok((!block.is_empty()).then_some((block.freeze(), self)));
            }
            if let Some(chunk) = self.input.try_next().await? {
                if !chunk.data.is_empty() {
                    validate(&chunk, self.rate)?;
                    self.remainder = chunk.data;
                }
                self.ended = chunk.is_final;
            } else {
                self.ended = true;
            }
        }
    }
}

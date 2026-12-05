//! Feed 80 ms PCM blocks even when the capture device or a file uses other sizes.
use super::{stt::Audio, wire};
use bytes::{Bytes, BytesMut};
use futures_util::{
    StreamExt, TryStreamExt,
    stream::{self, BoxStream},
};
use roomkit::{ChannelError, voice::AudioChunk};

pub(super) type Packets<'a> = BoxStream<'a, Result<Bytes, ChannelError>>;

pub(super) fn validate(chunk: &AudioChunk, rate: u32) -> Result<(), ChannelError> {
    if !wire::pcm_rate(rate)
        || chunk.sample_rate != rate
        || chunk.channels != 1
        || !matches!(chunk.format.as_str(), "pcm" | "pcm_s16le")
        || !chunk.data.len().is_multiple_of(2)
    {
        return Err(
            "Gradium STT requires mono PCM16 with one supported sample rate per stream".into(),
        );
    }
    Ok(())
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

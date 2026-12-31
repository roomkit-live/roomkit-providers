//! Mono audio in blocks of the size the service asks for.
use super::{QwenAudioInputError, mono};
use crate::Result;
use bytes::BytesMut;
use futures_util::{StreamExt, TryStreamExt, stream};
use roomkit::voice::AudioChunk;
use roomkit_providers_speech::Audio;

// The service asks for 1 to 16 KB at a time, about every 100 ms.
const SMALLEST: usize = 1024;

struct Packets<'a> {
    audio: Audio<'a>,
    held: BytesMut,
    rate: Option<u32>,
    ended: bool,
}

/// Gather short microphone frames and cut long passages.
pub(super) fn packets(audio: Audio<'_>) -> Audio<'_> {
    let packets = Packets {
        audio,
        held: BytesMut::new(),
        rate: None,
        ended: false,
    };
    stream::try_unfold(packets, Packets::next).boxed()
}

impl Packets<'_> {
    async fn next(mut self) -> Result<Option<(AudioChunk, Self)>> {
        while self.held.len() < SMALLEST && !self.ended {
            let Some(chunk) = self.audio.try_next().await? else {
                self.ended = true;
                break;
            };
            self.ended = chunk.is_final;
            if !chunk.data.is_empty() {
                if *self.rate.get_or_insert(chunk.sample_rate) != chunk.sample_rate {
                    return Err(QwenAudioInputError(
                        "Qwen Audio expects one sample rate per stream",
                    )
                    .into());
                }
                self.held.extend_from_slice(&mono(chunk)?);
            }
        }
        let Some(rate) = self.rate.filter(|_| !self.held.is_empty()) else {
            return Ok(None);
        };
        let tenth = (rate as usize / 10 * 2).max(SMALLEST);
        let data = self.held.split_to(tenth.min(self.held.len())).freeze();
        let chunk = AudioChunk {
            sample_rate: rate,
            ..AudioChunk::new(data)
        };
        Ok(Some((chunk, self)))
    }
}

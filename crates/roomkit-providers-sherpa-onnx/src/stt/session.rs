//! Bound the amount of native work that may outlive cancellation.
use super::{
    Audio, AudioChunk, BLOCK_BYTES, ChannelError, Decoder, TranscriptionResult, input_error,
};
use futures_util::TryStreamExt;
use std::collections::VecDeque;

pub(super) struct Session<'a> {
    audio: Audio<'a>,
    decoder: Decoder,
    fixed_rate: bool,
    remainder: Option<AudioChunk>,
    pending: VecDeque<TranscriptionResult>,
    eof: bool,
    done: bool,
}

pub(super) fn validate(chunk: &AudioChunk, fixed_rate: bool) -> Result<(), ChannelError> {
    if chunk.data.is_empty() {
        return Ok(());
    }
    if (fixed_rate && chunk.sample_rate != 16_000)
        || !(1..=192_000).contains(&chunk.sample_rate)
        || chunk.channels != 1
        || !matches!(chunk.format.as_str(), "pcm_s16le" | "pcm")
        || !chunk.data.len().is_multiple_of(2)
    {
        return Err(input_error(
            "Sherpa-ONNX STT expects mono signed little-endian PCM16",
        ));
    }
    Ok(())
}

impl<'a> Session<'a> {
    pub(super) fn new(audio: Audio<'a>, decoder: Decoder, fixed_rate: bool) -> Self {
        Self {
            audio,
            decoder,
            fixed_rate,
            remainder: None,
            pending: VecDeque::new(),
            eof: false,
            done: false,
        }
    }

    async fn read_block(&mut self) -> Result<Option<AudioChunk>, ChannelError> {
        let mut chunk = if let Some(remaining) = self.remainder.take() {
            remaining
        } else {
            let Some(incoming) = self.audio.try_next().await? else {
                return Ok(None);
            };
            validate(&incoming, self.fixed_rate)?;
            incoming
        };
        // Bound the work that can outlive cancellation even for a whole recording in one chunk.
        if chunk.data.len() > BLOCK_BYTES {
            let data = chunk.data.split_to(BLOCK_BYTES);
            let block = AudioChunk {
                data,
                is_final: false,
                ..chunk.clone()
            };
            self.remainder = Some(chunk);
            return Ok(Some(block));
        }
        Ok(Some(chunk))
    }

    pub(super) async fn next(
        mut self,
    ) -> Result<Option<(TranscriptionResult, Self)>, ChannelError> {
        loop {
            if let Some(result) = self.pending.pop_front() {
                return Ok(Some((result, self)));
            }
            if self.done {
                return Ok(None);
            }
            let chunk = if self.eof {
                None
            } else {
                self.read_block().await?
            };
            self.eof = chunk.as_ref().is_none_or(|c| c.is_final);
            let eof = self.eof;
            let mut decoder = self.decoder;
            let mut pending = self.pending;
            (self.decoder, self.pending, self.done) =
                tokio::task::spawn_blocking(move || -> Result<_, ChannelError> {
                    if let Some(chunk) = chunk {
                        decoder.feed(&chunk, &mut pending)?;
                    }
                    let done = eof && decoder.finish_block(&mut pending)?;
                    Ok((decoder, pending, done))
                })
                .await??;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_the_entire_chunk_before_native_decoding() {
        let mut chunk = AudioChunk::new(vec![0; BLOCK_BYTES + 1].into());
        assert!(validate(&chunk, true).is_err());
        chunk.data = vec![0; BLOCK_BYTES].into();
        assert!(validate(&chunk, true).is_ok());
        chunk.format = "opus".into();
        assert!(validate(&chunk, true).is_err());
        chunk.format = "pcm_s16le".into();
        chunk.sample_rate = 8000;
        assert!(validate(&chunk, true).is_err());
    }
}

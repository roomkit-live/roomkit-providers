use bytes::Bytes;
use roomkit::{
    ChannelError,
    voice::{AudioChunk, pipeline::PcmRateConverter},
};
pub(super) struct Pcm {
    pub(super) target: u32,
    source: u32,
    converter: PcmRateConverter,
    padding: usize,
}
impl Pcm {
    pub(super) fn new(rate: u32) -> Result<Self, ChannelError> {
        let target = if rate == 16000 { 16000 } else { 24000 };
        let mut converter = PcmRateConverter::new(rate, target)?;
        // The filter emits its delay as leading padding and drains the
        // last real samples on flush. Measure the padding with one sample
        // on the same converter, which resets on flush. Keep stream offsets
        // relative to the capture, even across very short chunks.
        let padding = if rate == target {
            0
        } else {
            let probe = converter.push(Bytes::from_static(&[0, 0]))?;
            (probe.len() + converter.flush().len())
                .saturating_sub(2 * target.div_ceil(rate) as usize)
        };
        Ok(Self {
            target,
            source: rate,
            converter,
            padding,
        })
    }
    pub(super) fn push(&mut self, c: AudioChunk) -> Result<Bytes, ChannelError> {
        if c.sample_rate != self.source
            || !matches!(c.format.as_str(), "pcm_s16le" | "pcm")
            || !matches!(c.channels, 1 | 2)
            || !c.data.len().is_multiple_of(2 * usize::from(c.channels))
        {
            return Err(
                "Meta STT requires complete mono or stereo PCM16 at a fixed input rate".into(),
            );
        }
        let mono = if c.channels == 1 {
            c.data
        } else {
            c.data
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|&[a, b, c, d]| {
                    i16::from_le_bytes([a, b])
                        .midpoint(i16::from_le_bytes([c, d]))
                        .to_le_bytes()
                })
                .collect()
        };
        let bytes = self.converter.push(mono)?;
        Ok(self.unpad(&bytes))
    }
    pub(super) fn flush(&mut self) -> Bytes {
        let tail = self.converter.flush();
        self.unpad(&tail)
    }
    fn unpad(&mut self, bytes: &Bytes) -> Bytes {
        let skip = self.padding.min(bytes.len());
        self.padding -= skip;
        bytes.slice(skip..)
    }
}

pub(super) fn pcm16(data: Bytes, width: u16) -> Result<Bytes, ChannelError> {
    match width {
        1 => Ok(data.iter().flat_map(|b| [0, *b]).collect()),
        2 => Ok(data),
        4 if data.len().is_multiple_of(4) => Ok(data
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|s| [s[2], s[3]])
            .collect()),
        _ => Err("Meta STT expects complete 8, 16 or 32 bit PCM frames".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn convert(rate: u32, block: usize) -> Result<Vec<u8>, ChannelError> {
        let mut pcm = Pcm::new(rate)?;
        let data = [0u8, 64].repeat(usize::try_from(rate)? / 10);
        let mut result = Vec::new();
        for samples in data.chunks(block) {
            let chunk = AudioChunk {
                sample_rate: rate,
                ..AudioChunk::new(Bytes::copy_from_slice(samples))
            };
            result.extend_from_slice(&pcm.push(chunk)?);
        }
        result.extend_from_slice(&pcm.flush());
        Ok(result)
    }

    #[test]
    fn resampling_preserves_the_capture_clock_across_chunk_boundaries() -> Result<(), ChannelError>
    {
        for rate in [8_000, 16_000, 24_000, 44_100, 48_000] {
            let whole = convert(rate, 10_000)?;
            assert_eq!(whole.len(), if rate == 16_000 { 3200 } else { 4800 });
            assert_eq!(convert(rate, 2)?, whole);
            assert!(
                whole
                    .first_chunk::<2>()
                    .is_some_and(|s| i16::from_le_bytes(*s) > 1000)
            );
            assert!(
                whole
                    .last_chunk::<2>()
                    .is_some_and(|s| i16::from_le_bytes(*s) > 1000)
            );
        }
        Ok(())
    }
}

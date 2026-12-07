use bytes::Bytes;
use roomkit::{
    ChannelError,
    voice::{AudioChunk, pipeline::PcmRateConverter},
};
pub(super) struct Pcm {
    pub(super) target: u32,
    source: u32,
    converter: PcmRateConverter,
}
impl Pcm {
    pub(super) fn new(rate: u32) -> Result<Self, ChannelError> {
        let target = if rate == 16000 { 16000 } else { 24000 };
        Ok(Self {
            target,
            source: rate,
            converter: PcmRateConverter::new(rate, target)?,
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
        self.converter.push(mono)
    }
    pub(super) fn flush(&mut self) -> Bytes {
        self.converter.flush()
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

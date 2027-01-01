//! Each direction of a call owns its G.722 prediction history.
use aiortp::audio::{Law, swap_l16};
use nanoaudio_g722::{G722Decoder, G722Encoder};
use roomkit::ChannelError;

pub(super) enum Codec<State> {
    G711(Law),
    G722(Box<State>),
    L16,
}

impl<State: Default> Codec<State> {
    pub(super) fn new(pt: u8) -> Result<Self, ChannelError> {
        match pt {
            0 => Ok(Self::G711(Law::Mu)),
            8 => Ok(Self::G711(Law::A)),
            9 => Ok(Self::G722(Box::default())),
            11 => Ok(Self::L16),
            _ => Err("unsupported RTP audio payload type".into()),
        }
    }
}

pub(super) type Encoder = Codec<G722Encoder>;
pub(super) type Decoder = Codec<G722Decoder>;

impl Encoder {
    pub(super) fn encode(&mut self, pcm: &[u8]) -> Result<Vec<u8>, ChannelError> {
        match self {
            Self::G711(law) => Ok(law.encode_pcm(pcm)),
            Self::L16 => Ok(swap_l16(pcm).ok_or("truncated L16 sample")?),
            Self::G722(state) => {
                let (pairs, tail) = pcm.as_chunks::<4>();
                let last = match tail {
                    [] => None,
                    [a, b] => Some(i16::from_le_bytes([*a, *b])),
                    _ => return Err("truncated G.722 PCM sample".into()),
                };
                let mut data = Vec::with_capacity(pcm.len().div_ceil(4));
                for &[a, b, c, d] in pairs {
                    data.push(
                        state.encode_pair(i16::from_le_bytes([a, b]), i16::from_le_bytes([c, d])),
                    );
                }
                if let Some(sample) = last {
                    data.push(state.encode_pair(sample, 0));
                }
                Ok(data)
            }
        }
    }
}

impl Decoder {
    pub(super) fn reset(&mut self) {
        if let Self::G722(state) = self {
            state.reset();
        }
    }

    pub(super) fn decode(&mut self, data: &[u8]) -> Option<Vec<u8>> {
        match self {
            Self::G711(law) => Some(law.decode_pcm(data)),
            Self::L16 => swap_l16(data),
            Self::G722(state) => {
                let mut pcm = Vec::with_capacity(data.len() * 4);
                for &byte in data {
                    for sample in state.decode_byte(byte) {
                        pcm.extend_from_slice(&sample.to_le_bytes());
                    }
                }
                Some(pcm)
            }
        }
    }
}

//! The service negotiates one wire format for both directions.
use super::Result;
use base64::{Engine, engine::general_purpose::STANDARD};
use roomkit_realtime::ConnectOptions;
use serde_json::{Value, json};

#[derive(Clone, Copy)]
enum Law {
    MuLaw,
    ALaw,
}
#[derive(Clone, Copy)]
pub(super) struct Format {
    input: u32,
    rate: u32,
    codec: Option<Law>,
}
impl Format {
    pub(super) fn new(o: &ConnectOptions) -> Result<Self> {
        let rate = o.output_sample_rate;
        let name = o
            .provider_config
            .as_ref()
            .and_then(|m| m.get("codec"))
            .map_or(Some("pcm"), Value::as_str);
        let codec = match (rate, name) {
            (16000 | 24000, Some("pcm" | "")) => None,
            (8000, Some("pcmu")) => Some(Law::MuLaw),
            (8000, Some("pcma")) => Some(Law::ALaw),
            _ => return Err("GPT-Live requires 16/24 kHz PCM or 8 kHz PCMU/PCMA".into()),
        };
        if o.input_sample_rate == 0 {
            return Err("input sample rate must be positive".into());
        }
        Ok(Self {
            input: o.input_sample_rate,
            rate,
            codec,
        })
    }
    pub(super) fn wire(self) -> Value {
        let mime = match self.codec {
            None => "audio/pcm",
            Some(Law::MuLaw) => "audio/pcmu",
            Some(Law::ALaw) => "audio/pcma",
        };
        json!({"type":mime,"rate":self.rate})
    }
    pub(super) fn encode(self, pcm: &[u8]) -> Result<String> {
        let resampled;
        let pcm = if self.rate == self.input {
            pcm
        } else {
            resampled = linear(pcm, self.input, self.rate)?;
            &resampled
        };
        match self.codec {
            None => Ok(STANDARD.encode(pcm)),
            Some(codec) if pcm.len().is_multiple_of(2) => Ok(STANDARD.encode(
                samples(pcm)
                    .map(|s| encode_g711(s, codec))
                    .collect::<Vec<_>>(),
            )),
            Some(_) => Err("G.711 requires complete PCM16 samples".into()),
        }
    }
    pub(super) fn decode(self, wire: &str) -> Result<Vec<u8>> {
        let bytes = STANDARD.decode(wire)?;
        match self.codec {
            None => Ok(bytes),
            Some(codec) => Ok(bytes
                .into_iter()
                .flat_map(|b| decode_g711(b, codec).to_le_bytes())
                .collect()),
        }
    }
}
fn samples(pcm: &[u8]) -> impl Iterator<Item = i16> + '_ {
    pcm.as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(i16::from_le_bytes)
}
pub(super) fn active(pcm: &[u8]) -> bool {
    let energy: u128 = samples(pcm)
        .map(|s| u128::from(s.unsigned_abs()).pow(2))
        .sum();
    energy * 1_000_000 > (pcm.len() / 2) as u128 * 32768_u128.pow(2)
}
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Match Python's binary64 interpolation and truncation of positions and signed samples."
)]
fn linear(pcm: &[u8], input: u32, output: u32) -> Result<Vec<u8>> {
    let source = pcm.as_chunks::<2>().0;
    let count = source
        .len()
        .checked_mul(output as usize)
        .ok_or("audio buffer too large")?
        / input as usize;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(count.checked_mul(2).ok_or("audio buffer too large")?)?;
    for i in 0..count {
        let pos = i as f64 * source.len().saturating_sub(1) as f64
            / count.saturating_sub(1).max(1) as f64;
        let index = pos as usize;
        let first = i16::from_le_bytes(*source.get(index).ok_or("invalid sample position")?);
        let sample = source.get(index + 1).map_or(first, |raw| {
            let frac = pos.fract();
            (f64::from(first) * (1.0 - frac) + f64::from(i16::from_le_bytes(*raw)) * frac) as i16
        });
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    Ok(bytes)
}
#[expect(
    clippy::cast_possible_truncation,
    reason = "G.711 segments pack four mantissa bits and three exponent bits."
)]
fn encode_g711(sample: i16, codec: Law) -> u8 {
    match codec {
        Law::MuLaw => {
            let sample = sample >> 2;
            let mask = if sample < 0 { 0x7f } else { 0xff };
            let mag = sample.unsigned_abs().min(8159) + 33;
            let segment = mag.ilog2().saturating_sub(5);
            let code = if segment >= 8 {
                127
            } else {
                (segment << 4) | u32::from((mag >> (segment + 1)) & 15)
            };
            code as u8 ^ mask
        }
        Law::ALaw => {
            let sample = sample >> 3;
            let (mag, mask) = if sample < 0 {
                ((sample + 1).unsigned_abs(), 0x55)
            } else {
                (sample.unsigned_abs(), 0xd5)
            };
            let segment = mag.max(1).ilog2().saturating_sub(4);
            let code = (segment << 4) | u32::from((mag >> segment.max(1)) & 15);
            code as u8 ^ mask
        }
    }
}
fn decode_g711(byte: u8, codec: Law) -> i16 {
    let (byte, mu) = match codec {
        Law::MuLaw => (!byte, true),
        Law::ALaw => (byte ^ 0x55, false),
    };
    let seg = (byte >> 4) & 7;
    let mantissa = i16::from(byte & 15);
    let mag = if mu {
        (((mantissa << 3) + 132) << seg) - 132
    } else if seg == 0 {
        (mantissa << 4) + 8
    } else {
        ((mantissa << 4) + 264) << (seg - 1)
    };
    if (byte & 128 != 0) == mu { -mag } else { mag }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn hash(bytes: impl IntoIterator<Item = u8>) -> u64 {
        bytes.into_iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        })
    }
    #[test]
    fn every_g711_code_matches_the_python_codec() {
        // FNV-1a over Python's _get_codec outputs in the same order.
        for (law, encoded, decoded) in [
            (Law::MuLaw, 0xd5ee_23f7_d0ff_ae91, 0xb91e_65d6_8481_a1a8),
            (Law::ALaw, 0xf030_666e_b780_cf25, 0x693a_40ca_62a3_d2a5),
        ] {
            assert_eq!(
                hash((i16::MIN..=i16::MAX).map(|s| encode_g711(s, law))),
                encoded
            );
            assert_eq!(
                hash((0..=255).flat_map(|b| decode_g711(b, law).to_le_bytes())),
                decoded
            );
        }
    }
    #[test]
    fn interpolation_matches_the_python_linear_resampler_byte_for_byte() {
        let pcm: Vec<_> = [-32768_i16, -12345, -1, 0, 997, 11009, 32767]
            .into_iter()
            .flat_map(i16::to_le_bytes)
            .collect();
        for (input, output, golden) in [
            (16000, 24000, "AIAwtdrf//8AAEwB5QP3HVVH/38="),
            (24000, 16000, "AID//+UD/38="),
            (16000, 8000, "AIAAAP9/"),
        ] {
            assert_eq!(
                STANDARD.encode(linear(&pcm, input, output).unwrap()),
                golden
            );
        }
    }
    #[test]
    fn checks_both_directions_and_forwards_silence() {
        for (rate, codec, valid) in [
            (8000, "pcm", false),
            (16000, "pcmu", false),
            (44100, "pcm", false),
            (8000, "pcma", true),
            (8000, "pcmu", true),
            (24000, "pcm", true),
            (16000, "", true),
        ] {
            let o = ConnectOptions {
                input_sample_rate: rate,
                output_sample_rate: rate,
                provider_config: Some(serde_json::from_value(json!({"codec":codec})).unwrap()),
                ..Default::default()
            };
            let format = Format::new(&o);
            assert_eq!(format.is_ok(), valid);
            if let Ok(f) = format {
                let encoded = f.encode(&[0, 0, 0, 0]).unwrap();
                let decoded = f.decode(&encoded).unwrap();
                assert_eq!(decoded.len(), 4);
                assert!(!active(&decoded));
                if rate == 8000 {
                    assert!(f.encode(&[1]).is_err());
                }
            }
        }
        assert!(active(&100_i16.to_le_bytes()));
    }
}

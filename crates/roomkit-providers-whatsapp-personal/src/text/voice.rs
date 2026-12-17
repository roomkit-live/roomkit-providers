//! Outbound push-to-talk notes. PCM and encrypted upload details stay in memory.
use ogg::writing::{
    PacketWriteEndInfo::{EndPage, EndStream, NormalPacket},
    PacketWriter,
};
use opus::{Application, Bitrate, Channels, Encoder};
use whatsapp_rust::{prelude::Client, wacore::download::MediaType, waproto::whatsapp::Message};

use crate::Error;

const MAX_SECONDS: u32 = 120;
const SERIAL: u32 = 1; // One logical stream per attachment.

pub(super) struct Voice {
    pcm: Vec<u8>,
    rate: u32,
}

struct Encoded {
    ogg: Vec<u8>,
    seconds: u32,
    waveform: Vec<u8>,
}

impl Voice {
    pub(super) fn new(pcm: &[u8], rate: u32) -> Result<Self, Error> {
        if !matches!(rate, 8000 | 12000 | 16000 | 24000 | 48000)
            || pcm.is_empty()
            || !pcm.len().is_multiple_of(2)
            || pcm.len() > (2 * MAX_SECONDS * rate) as usize
        {
            return Err(Error::Invalid("Invalid WhatsApp voice note"));
        }
        Ok(Self {
            pcm: pcm.to_vec(),
            rate,
        })
    }

    // Ogg Opus granule positions always count 48 kHz samples. Include the
    // encoder delay and trim only the final packet's padding on playback.
    fn encode(self) -> Option<Encoded> {
        let mut encoder = Encoder::new(self.rate, Channels::Mono, Application::Voip).ok()?;
        encoder.set_bitrate(Bitrate::Bits(32000)).ok()?;
        let delay = u32::try_from(encoder.get_lookahead().ok()?).ok()?;
        let scale = 48000 / self.rate;
        let skip = u16::try_from(delay * scale).ok()?;
        let mut head = b"OpusHead\x01\x01".to_vec();
        head.extend(skip.to_le_bytes());
        head.extend(self.rate.to_le_bytes());
        head.extend([0, 0, 0]); // No gain, mono mapping family 0.
        let mut writer = PacketWriter::new(Vec::new());
        writer.write_packet(head, SERIAL, EndPage, 0).ok()?;
        writer
            .write_packet(
                &b"OpusTags\x07\0\0\0RoomKit\0\0\0\0"[..],
                SERIAL,
                EndPage,
                0,
            )
            .ok()?;

        let samples = u32::try_from(self.pcm.len() / 2).ok()?;
        let end = (samples + delay) * scale;
        let frame = self.rate / 50;
        let mut pcm: Vec<i16> = self
            .pcm
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| i16::from_le_bytes(*pair))
            .collect();
        let waveform = waveform(&pcm);
        let frames = (samples + delay).div_ceil(frame);
        pcm.resize((frames * frame) as usize, 0);
        for (n, block) in (1..=frames).zip(pcm.chunks_exact(frame as usize)) {
            let packet = encoder.encode_vec(block, 1275).ok()?;
            let (boundary, granule) = if n == frames {
                (EndStream, end)
            } else if n % 50 == 0 {
                (EndPage, n * 960)
            } else {
                (NormalPacket, n * 960)
            };
            writer
                .write_packet(packet, SERIAL, boundary, u64::from(granule))
                .ok()?;
        }
        Some(Encoded {
            ogg: writer.into_inner(),
            seconds: samples.div_ceil(self.rate),
            waveform,
        })
    }

    pub(super) async fn upload(self, client: &Client) -> Option<Message> {
        let note = tokio::task::spawn_blocking(move || self.encode())
            .await
            .ok()??;
        let upload = client
            .upload(
                note.ogg,
                MediaType::Ptt,
                whatsapp_rust::upload::UploadOptions::new(),
            )
            .await
            .ok()?;
        let mut message = Message::default();
        let audio = message.audio_message.get_or_insert_default();
        audio.ptt = Some(true);
        audio.mimetype = Some("audio/ogg; codecs=opus".into());
        audio.seconds = Some(note.seconds);
        audio.waveform = Some(note.waveform);
        audio.url = Some(upload.url);
        audio.direct_path = Some(upload.direct_path);
        audio.media_key = Some(upload.media_key.to_vec());
        audio.media_key_timestamp = Some(upload.media_key_timestamp);
        audio.file_sha256 = Some(upload.file_sha256.to_vec());
        audio.file_enc_sha256 = Some(upload.file_enc_sha256.to_vec());
        audio.file_length = Some(upload.file_length);
        audio.streaming_sidecar = upload.streaming_sidecar;
        Some(message)
    }
}

// WhatsApp displays a 64-bar preview. Normalize mean amplitudes to 0..100.
fn waveform(samples: &[i16]) -> Vec<u8> {
    let mut levels = [0_u32; 64];
    for (i, level) in levels.iter_mut().enumerate() {
        let from = i * samples.len() / 64;
        let end = (i + 1) * samples.len() / 64;
        if let Some(block) = samples.get(from..end).filter(|block| !block.is_empty()) {
            let sum: u64 = block.iter().map(|s| u64::from(s.unsigned_abs())).sum();
            *level = u32::try_from(sum / block.len() as u64).unwrap_or_default();
        }
    }
    let peak = levels.iter().copied().max().unwrap_or_default().max(1);
    levels
        .map(|value| u8::try_from(value * 100 / peak).unwrap_or_default())
        .to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_notes_roundtrip_through_the_inbound_opus_decoder() {
        for rate in [8000_u32, 12000, 16000, 24000, 48000] {
            let pcm: Vec<u8> = (0..rate + 7)
                .flat_map(|n| {
                    if (n * 880 / rate).is_multiple_of(2) {
                        10000_i16
                    } else {
                        -10000_i16
                    }
                    .to_le_bytes()
                })
                .collect();
            let note = Voice::new(&pcm, rate).unwrap().encode().unwrap();
            assert_eq!(note.seconds, 2);
            assert_eq!(note.waveform, vec![100; 64]);
            assert!(note.ogg.starts_with(b"OggS"));
            let decoded = super::super::media::decode_note(note.ogg).unwrap();
            assert!((31000..34000).contains(&decoded.len()));
            assert!(decoded.iter().any(|s| *s != 0));
        }
    }

    #[test]
    fn invalid_pcm_never_reaches_the_outbox() {
        for (data, rate) in [(&[][..], 24000), (&[0][..], 24000), (&[0, 0][..], 44100)] {
            assert!(Voice::new(data, rate).is_err());
        }
        assert!(Voice::new(&vec![0; 120 * 16000 + 2], 8000).is_err());
        assert_eq!(waveform(&[0; 100]), vec![0; 64]);
    }
}

//! One mono Opus stream in each direction. WebSocket boundaries need not be Ogg pages.
use super::Result;
use ogg::{
    reading::{BasePacketReader, PageParser},
    writing::{PacketWriteEndInfo::EndPage, PacketWriter},
};
use opus::{Application, Channels, Decoder, Encoder};

pub(super) struct Codec {
    encoder: Encoder,
    writer: PacketWriter<'static, Vec<u8>>,
    position: u64,
    samples: Vec<i16>,
    frame: usize,
    decoder: Decoder,
    reader: BasePacketReader,
    serial: Option<u32>,
    pending: Vec<u8>,
}

impl Codec {
    pub(super) fn new(rate: u32) -> Result<Self> {
        if !matches!(rate, 16000 | 24000) {
            return Err("PersonaPlex requires 16 or 24 kHz input".into());
        }
        let mut writer = PacketWriter::new(vec![1]);
        let mut head = b"OpusHead\x01\x01\0\0".to_vec();
        head.extend(rate.to_le_bytes());
        head.extend([0; 3]);
        writer.write_packet(head, 1, EndPage, 0)?;
        writer.write_packet(&b"OpusTags\x07\0\0\0RoomKit\0\0\0\0"[..], 1, EndPage, 0)?;
        Ok(Self {
            encoder: Encoder::new(rate, Channels::Mono, Application::Voip)?,
            writer,
            position: 0,
            samples: Vec::new(),
            frame: rate as usize / 50,
            decoder: Decoder::new(24000, Channels::Mono)?,
            reader: BasePacketReader::new(),
            serial: None,
            pending: Vec::new(),
        })
    }
    pub(super) fn encode(&mut self, pcm: &[u8]) -> Result<Option<Vec<u8>>> {
        self.samples.extend(
            pcm.as_chunks::<2>()
                .0
                .iter()
                .map(|s| i16::from_le_bytes(*s)),
        );
        if self.samples.len() < self.frame {
            return Ok(None);
        }
        for chunk in self.samples.chunks_exact(self.frame) {
            let data = self.encoder.encode_vec(chunk, 1275)?;
            self.position += 960; // Opus granule positions always use the 48 kHz clock.
            self.writer.write_packet(data, 1, EndPage, self.position)?;
        }
        self.samples
            .drain(..self.samples.len() / self.frame * self.frame);
        Ok(Some(std::mem::replace(self.writer.inner_mut(), vec![1])))
    }

    pub(super) fn decode(&mut self, data: &[u8]) -> Result<Vec<i16>> {
        if data.len() > 1024 * 1024 {
            return Err("Excessive PersonaPlex frame".into());
        }
        self.pending.extend_from_slice(data);
        let mut pcm = Vec::new();
        let mut used = 0;
        while let Some(size) = self.read_page(used)? {
            used += size;
            while let Some(packet) = self.reader.read_packet() {
                if packet.data.starts_with(b"OpusHead") || packet.data.starts_with(b"OpusTags") {
                    continue;
                }
                let mut buf = [0; 2880];
                let count = self.decoder.decode(&packet.data, &mut buf, false)?;
                pcm.extend_from_slice(buf.get(..count).ok_or("Invalid Opus length")?);
                if pcm.len() > 24000 * 5 {
                    return Err("Excessive PersonaPlex audio".into());
                }
            }
        }
        self.pending.drain(..used);
        Ok(pcm)
    }

    fn read_page(&mut self, used: usize) -> Result<Option<usize>> {
        let bytes = self.pending.get(used..).ok_or("Invalid Ogg offset")?;
        let Some(header) = bytes.first_chunk::<27>() else {
            return Ok(None);
        };
        let (mut parser, len) = PageParser::new(*header)?;
        let Some(lacing) = bytes.get(27..27 + len) else {
            return Ok(None);
        };
        let end = 27 + len + parser.parse_segments(lacing.to_vec());
        let Some(data) = bytes.get(27 + len..end) else {
            return Ok(None);
        };
        // A live mono stream has one serial and each Opus packet fits on a page.
        let serial = u32::from_le_bytes([header[14], header[15], header[16], header[17]]);
        if *self.serial.get_or_insert(serial) != serial || lacing.last() == Some(&255) {
            return Err("Unexpected PersonaPlex Ogg stream".into());
        }
        self.reader
            .push_page(parser.parse_packet_data(data.to_vec())?)?;
        Ok(Some(end))
    }
}

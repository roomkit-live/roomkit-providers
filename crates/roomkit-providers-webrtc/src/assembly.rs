//! Joins RTP packets into encoded pictures.
//!
//! A picture leaves with its last packet. The media stack's `SampleBuilder` holds each one until
//! the next begins, which takes seconds when a shared screen stands still.
use super::codec::VideoCodec;
use bytes::Bytes;
use rtc::rtp::{
    codec::{h264::H264Packet, vp8::Vp8Packet},
    packet::Packet as RtpPacket,
    packetizer::Depacketizer,
};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// Packets held while a retransmission may still fill a gap, and for how long.
const HELD: u16 = 2048;
const REORDER: Duration = Duration::from_millis(250);

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Assembled {
    pub(super) data: Bytes,
    /// On the RTP clock.
    pub(super) timestamp: u32,
    /// Pictures are missing before this one.
    pub(super) after_loss: bool,
}

pub(super) struct Assembler {
    codec: VideoCodec,
    /// In sequence, with the time of arrival. A gap is never last.
    held: VecDeque<Option<(Instant, RtpPacket)>>,
    /// The sequence number of the first one.
    next: Option<u16>,
    lost: bool,
}
impl Assembler {
    pub(super) fn new(codec: VideoCodec) -> Self {
        Self {
            codec,
            held: VecDeque::new(),
            next: None,
            lost: false,
        }
    }

    pub(super) fn push(&mut self, now: Instant, packet: RtpPacket) {
        let number = packet.header.sequence_number;
        let mut ahead = number.wrapping_sub(*self.next.get_or_insert(number));
        if ahead > u16::MAX / 2 {
            return; // Late, or a duplicate.
        }
        if ahead >= HELD {
            self.held.clear();
            self.next = Some(number);
            self.lost = true;
            ahead = 0;
        }
        let place = usize::from(ahead);
        if self.held.len() <= place {
            self.held.resize_with(place + 1, || None);
        }
        if let Some(held) = self.held.get_mut(place) {
            *held = Some((now, packet));
        }
    }

    /// The next complete picture. Call until there is none.
    pub(super) fn pop(&mut self, now: Instant) -> Option<Assembled> {
        loop {
            if let Some(count) = self.complete() {
                let packets: Vec<_> = (0..count).filter_map(|_| self.advance()).collect();
                let Some(timestamp) = packets
                    .iter()
                    .find(|packet| !packet.payload.is_empty())
                    .map(|packet| packet.header.timestamp)
                else {
                    continue; // Bandwidth probes.
                };
                if let Some(data) = self.join(&packets) {
                    return Some(Assembled {
                        data,
                        timestamp,
                        after_loss: std::mem::take(&mut self.lost),
                    });
                }
                self.lost = true;
            } else {
                let gap = self.held.iter().position(Option::is_none)?;
                let (since, _) = self.held.iter().skip(gap).flatten().next()?;
                if now.duration_since(*since) < REORDER {
                    return None;
                }
                self.skip();
            }
        }
    }

    /// How many packets the first picture has, once all have arrived.
    fn complete(&self) -> Option<usize> {
        let (_, first) = self.held.front()?.as_ref()?;
        for (place, packet) in self.held.iter().enumerate() {
            let (_, packet) = packet.as_ref()?;
            if packet.header.timestamp != first.header.timestamp {
                return Some(place);
            }
            if packet.header.marker {
                return Some(place + 1);
            }
        }
        None
    }

    fn advance(&mut self) -> Option<RtpPacket> {
        let packet = self.held.pop_front()?;
        self.next = self.next.map(|next| next.wrapping_add(1));
        packet.map(|(_, packet)| packet)
    }

    /// Give up the first gap and what remains of its picture.
    fn skip(&mut self) {
        let mut damaged = None;
        while let Some(Some(_)) = self.held.front() {
            damaged = self.advance().map(|packet| packet.header.timestamp);
        }
        while let Some(None) = self.held.front() {
            self.advance();
        }
        while let Some(Some((_, packet))) = self.held.front()
            && (damaged == Some(packet.header.timestamp) || !self.opens(&packet.payload))
        {
            self.advance();
        }
        self.lost = true;
    }

    /// Whether a picture can start with this payload.
    fn opens(&self, payload: &Bytes) -> bool {
        match self.codec {
            // The first partition opens a picture. Later ones also set the start bit.
            VideoCodec::Vp8 => payload.first().is_some_and(|byte| byte & 0x17 == 0x10),
            VideoCodec::H264 => H264Packet::default().is_partition_head(payload),
        }
    }

    fn join(&self, packets: &[RtpPacket]) -> Option<Bytes> {
        let mut payloads = packets
            .iter()
            .map(|packet| &packet.payload)
            .filter(|payload| !payload.is_empty())
            .peekable();
        if !self.opens(payloads.peek()?) {
            return None;
        }
        let mut data = Vec::new();
        let mut units = H264Packet::default();
        for payload in payloads {
            let part = match self.codec {
                // Optional descriptor fields must not carry over to the next packet.
                VideoCodec::Vp8 => Vp8Packet::default().depacketize(payload),
                VideoCodec::H264 => units.depacketize(payload),
            };
            data.extend_from_slice(&part.ok()?);
        }
        Some(data.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A VP8 packet. The first of a picture sets the start bit.
    fn packet(number: u16, timestamp: u32, first: bool, last: bool) -> RtpPacket {
        let mut packet = RtpPacket::default();
        packet.header.sequence_number = number;
        packet.header.timestamp = timestamp;
        packet.header.marker = last;
        let [_, low] = number.to_be_bytes();
        packet.payload = vec![if first { 0x10 } else { 0 }, low, 0, 0].into();
        packet
    }

    fn picture(numbers: &[u8], timestamp: u32, after_loss: bool) -> Assembled {
        let data: Vec<_> = numbers.iter().flat_map(|low| [*low, 0, 0]).collect();
        Assembled {
            data: data.into(),
            timestamp,
            after_loss,
        }
    }

    #[test]
    fn a_picture_leaves_with_its_last_packet() {
        let now = Instant::now();
        let mut packets = Assembler::new(VideoCodec::Vp8);
        // The sequence number wraps inside the picture, and two packets change places.
        packets.push(now, packet(u16::MAX, 0, true, false));
        packets.push(now, packet(1, 0, false, true));
        assert_eq!(packets.pop(now), None);
        packets.push(now, packet(0, 0, false, false));
        assert_eq!(packets.pop(now), Some(picture(&[255, 0, 1], 0, false)));
        // Neither a duplicate nor a bandwidth probe is a picture.
        packets.push(now, packet(1, 0, false, true));
        let mut probe = packet(2, 0, false, false);
        probe.payload = Bytes::new();
        packets.push(now, probe);
        packets.push(now, packet(3, 3000, true, true));
        assert_eq!(packets.pop(now), Some(picture(&[3], 3000, false)));
        assert_eq!(packets.pop(now), None);
    }

    #[test]
    fn a_gap_delays_the_pictures_behind_it_only_briefly() {
        let now = Instant::now();
        let mut packets = Assembler::new(VideoCodec::Vp8);
        packets.push(now, packet(1, 0, true, false));
        // Packets 2 and 5 are lost, in two pictures.
        packets.push(now, packet(3, 0, false, true));
        packets.push(now, packet(4, 3000, true, false));
        packets.push(now, packet(6, 6000, true, true));
        assert_eq!(packets.pop(now + REORDER / 2), None);
        // A retransmission still arrives in time.
        let mut repaired = Assembler::new(VideoCodec::Vp8);
        repaired.push(now, packet(1, 0, true, false));
        repaired.push(now, packet(3, 0, false, true));
        repaired.push(now + REORDER / 2, packet(2, 0, false, false));
        assert_eq!(
            repaired.pop(now + REORDER),
            Some(picture(&[1, 2, 3], 0, false))
        );

        assert_eq!(packets.pop(now + REORDER), Some(picture(&[6], 6000, true)));
        // A long interruption starts over.
        packets.push(now, packet(7 + HELD, 9000, true, true));
        assert_eq!(packets.pop(now), Some(picture(&[7], 9000, true)));
        packets.push(now, packet(8 + HELD, 12_000, true, true));
        assert_eq!(packets.pop(now), Some(picture(&[8], 12_000, false)));
    }
}

//! A connected socket pair fixes the media peer independently of signaling.
use crate::{
    lock,
    media::control::{self, Reports},
    transport::Sockets,
};
use aiortp::{
    rtcp::{self, Block},
    rtp::Packet,
    sender::Sender,
    session::{VideoOutput, VideoSession},
    video::Codec,
};
use roomkit::ChannelError;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::net::UdpSocket;
use uuid::Uuid;

pub(super) struct Wire {
    pub codec: Codec,
    pub pt: u8,
    pub clock: u32,
    io: Mutex<Option<Media>>,
}

struct Media {
    sockets: Sockets,
    sender: Sender,
    session: VideoSession,
}

pub(super) struct Receiver {
    media: UdpSocket,
    reports: Reports,
    epoch: Instant,
    control: Vec<u8>,
}

impl Wire {
    pub(super) fn open(
        sockets: Sockets,
        codec: Codec,
        pt: u8,
        clock: u32,
    ) -> Result<(Arc<Self>, Receiver), ChannelError> {
        if clock == 0 || pt > 127 {
            return Err("invalid video payload type or clock".into());
        }
        let (ssrc, seq, _, _) = Uuid::new_v4().as_fields();
        let receiver = Receiver {
            media: UdpSocket::from_std(sockets.media.try_clone()?)?,
            reports: Reports::new(ssrc, Duration::from_secs(5), sockets.control.try_clone()?)?,
            epoch: Instant::now(),
            control: vec![0; 65536],
        };
        let io = Media {
            sockets,
            sender: Sender::new(ssrc, seq, 0, true, false),
            session: VideoSession::new(codec, pt, 128).ok_or("invalid video jitter settings")?,
        };
        Ok((
            Arc::new(Self {
                codec,
                pt,
                clock,
                io: Mutex::new(Some(io)),
            }),
            receiver,
        ))
    }

    #[cfg(feature = "sip")]
    pub(super) fn retarget(&self, peer: std::net::SocketAddr) -> Result<(), ChannelError> {
        let guard = lock(&self.io);
        guard
            .as_ref()
            .ok_or("video call ended")?
            .sockets
            .retarget(peer)?;
        Ok(())
    }

    pub(super) fn close(&self) {
        if let Some(media) = lock(&self.io).take() {
            control::bye(&media.sockets.control, media.sender.ssrc);
        }
    }

    pub(super) fn send(&self, data: &[u8], ms: Option<f64>, key: bool) -> Result<(), ChannelError> {
        let ticks = timestamp(ms.unwrap_or_default(), self.clock)?;
        let units = if self.codec == Codec::H264 {
            nal_units(data)
        } else {
            vec![data.to_vec()]
        };
        let mut guard = lock(&self.io);
        let io = guard.as_mut().ok_or("video session ended")?;
        for part in io.session.packetize(&units, 1400, key)? {
            let data = io
                .sender
                .prepare(self.pt, part.payload, ticks, part.marker)?;
            io.sockets.media.send(&data)?;
            io.sender.sent(data)?;
        }
        Ok(())
    }

    pub(super) fn keyframe(&self) {
        if let Some(io) = lock(&self.io).as_ref() {
            io.feedback(206, &[]);
        }
    }

    pub(super) fn passthrough(&self, enabled: bool) {
        if let Some(io) = lock(&self.io).as_mut() {
            io.session.set_passthrough(enabled);
        }
    }
}

impl Receiver {
    pub(super) async fn next(&mut self, wire: &Wire, buf: &mut [u8]) -> Option<VideoOutput> {
        loop {
            tokio::select! {
                result = self.media.recv(buf) => {
                    if let Ok(n) = result
                        && let Ok(packet) = Packet::parse(buf.get(..n)?)
                        && let Some(batch) = self.receive(wire, &packet)
                    {
                        return Some(batch);
                    }
                }
                result = self.reports.socket.recv(&mut self.control) => {
                    if let Ok(n) = result {
                        let bytes = self.control.get(..n)?;
                        self.reports.receive(bytes);
                        lock(&wire.io).as_ref()?.retransmit(bytes);
                    }
                }
                () = tokio::time::sleep_until(self.reports.next) => {
                    let mut guard = lock(&wire.io);
                    let io = guard.as_mut()?;
                    self.reports.report(&io.sender, &mut io.session.source, &io.sockets.control);
                }
            }
        }
    }

    fn receive(&self, wire: &Wire, packet: &Packet) -> Option<VideoOutput> {
        let elapsed = self.epoch.elapsed().as_nanos() * u128::from(wire.clock) / 1_000_000_000;
        let ticks = u32::try_from(elapsed & u128::from(u32::MAX)).ok()?;
        let mut guard = lock(&wire.io);
        let io = guard.as_mut()?;
        let batch = io.session.receive(packet, ticks)?;
        if !batch.missing.is_empty() {
            io.feedback(205, &rtcp::pack_nack(&batch.missing));
        }
        if batch.request_keyframe {
            io.feedback(206, &[]);
        }
        Some(batch)
    }
}

impl Media {
    fn feedback(&self, kind: u8, data: &[u8]) {
        let Some(remote) = self.session.source.ssrc else {
            return;
        };
        let mut payload = self.sender.ssrc.to_be_bytes().to_vec();
        payload.extend(remote.to_be_bytes());
        payload.extend(data);
        let block = Block {
            kind,
            count: 1,
            payload,
        };
        if let Ok(bytes) = block.encode() {
            drop(self.sockets.control.send(&bytes));
        }
    }

    fn retransmit(&self, bytes: &[u8]) {
        let Ok(blocks) = Block::parse_compound(bytes) else {
            return;
        };
        for block in blocks {
            if block.kind == 205
                && block.count == 1
                && let Some((header, seqs)) = block.payload.split_first_chunk::<8>()
                && header.get(4..) == Some(&self.sender.ssrc.to_be_bytes()[..])
                && let Ok(missing) = rtcp::nack(seqs)
            {
                for seq in missing.into_iter().take(128) {
                    if let Some(packet) = self.sender.retransmit(seq) {
                        drop(self.sockets.media.send(packet));
                    }
                }
            }
        }
    }
}

fn timestamp(ms: f64, clock: u32) -> Result<u32, ChannelError> {
    let ticks = ms * f64::from(clock) / 1000.0;
    if !ticks.is_finite() || ticks < 0.0 {
        return Err("invalid video timestamp".into());
    }
    // The nonnegative remainder fits in the 32-bit RTP timestamp. Drop sub-tick fractions.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "bounded unsigned clock above"
    )]
    let timestamp = (ticks % 4_294_967_296.0) as u32;
    Ok(timestamp)
}

// A frame may contain parameter sets and a picture, all sharing one marker.
fn nal_units(data: &[u8]) -> Vec<Vec<u8>> {
    if !data.starts_with(&[0, 0, 1]) && !data.starts_with(&[0, 0, 0, 1]) {
        return vec![data.to_vec()];
    }
    let mut units = Vec::new();
    let mut start = 0;
    for (pos, _) in data.windows(3).enumerate().filter(|(_, w)| *w == [0, 0, 1]) {
        let end = if pos > start && data.get(pos - 1) == Some(&0) {
            pos - 1
        } else {
            pos
        };
        if let Some(unit) = data.get(start..end).filter(|b| !b.is_empty()) {
            units.push(unit.to_vec());
        }
        start = pos + 3;
    }
    if let Some(unit) = data.get(start..).filter(|b| !b.is_empty()) {
        units.push(unit.to_vec());
    }
    units
}

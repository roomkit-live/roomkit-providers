use super::{Socket, Transport, lock};
use aiortp::{
    rtcp::{
        Block, pack_sdes,
        report::{ReceiverInfo, Report, SenderInfo},
    },
    session::Source,
};
use std::net::UdpSocket;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::time::Instant;
use uuid::Uuid;

pub(super) struct Reports {
    pub socket: Socket,
    pub next: Instant,
    interval: Duration,
    ssrc: u32,
    last: Option<(u32, u64, Instant)>,
}

fn schedule(interval: Duration) -> Instant {
    let fraction = f64::from(Uuid::new_v4().as_fields().0) / f64::from(u32::MAX);
    Instant::now() + interval.mul_f64(0.5 + fraction)
}

fn ntp() -> u64 {
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let fraction = (u64::from(time.subsec_nanos()) << 32) / 1_000_000_000;
    ((time.as_secs() + 2_208_988_800) << 32) | fraction
}

impl Reports {
    pub(super) fn new(ssrc: u32, interval: Duration, socket: UdpSocket) -> std::io::Result<Self> {
        Ok(Self {
            ssrc,
            socket: Socket::from_std(socket)?,
            next: schedule(interval),
            interval,
            last: None,
        })
    }

    pub(super) fn receive(&mut self, bytes: &[u8]) {
        let Ok(blocks) = Block::parse_compound(bytes) else {
            return;
        };
        for block in blocks {
            if let Ok(report) = Report::parse(&block)
                && let Some(info) = report.sender
            {
                self.last = Some((report.ssrc, info.ntp_timestamp, Instant::now()));
            }
        }
    }

    pub(super) fn send(&mut self, transport: &Transport, source: &mut Source) {
        self.next = schedule(self.interval);
        let last = self
            .last
            .filter(|(id, _, _)| Some(*id) == source.ssrc)
            .map(|(_, ts, time)| (ts, time.elapsed()));
        let receiver = ReceiverInfo::sample(source, last);
        let guard = lock(&transport.output);
        let Some(output) = guard.as_ref() else {
            return;
        };
        let sender =
            (output.sender.packets_sent != 0).then(|| SenderInfo::snapshot(&output.sender, ntp()));
        if sender.is_none() && receiver.is_none() {
            return;
        }
        let report = Report {
            ssrc: self.ssrc,
            sender,
            reports: receiver.into_iter().collect(),
        };
        let result = compound(&report)
            .ok()
            .and_then(|data| output.sockets.control.send(&data).ok());
        if result.is_none() {
            tracing::debug!("RTP control report unavailable");
        }
    }
}

fn compound(report: &Report) -> Result<Vec<u8>, &'static str> {
    let mut data = report.block()?.encode()?;
    let items = vec![(1, b"aiortp".to_vec())];
    let desc = Block {
        kind: 202,
        count: 1,
        payload: pack_sdes(&[(report.ssrc, items)])?,
    };
    data.extend(desc.encode()?);
    Ok(data)
}

pub(super) fn bye(socket: &UdpSocket, ssrc: u32) {
    let block = Block {
        kind: 203,
        count: 1,
        payload: ssrc.to_be_bytes().to_vec(),
    };
    if block
        .encode()
        .ok()
        .and_then(|packet| socket.send(&packet).ok())
        .is_none()
    {
        tracing::debug!("RTP control goodbye unavailable");
    }
}

//! The capacity of a call's path, and the limits that viewers set on a source's bitrate.
use super::{connection::State, lock};
use rtc::{
    interceptor::{
        BandwidthEstimator, CongestionControlBuilder, Interceptor, NackGeneratorBuilder,
        NackResponderBuilder, OveruseDetector, Packet, PacketReport, RateCalculator, Registry,
        SlopeEstimator, Slot, StreamInfo, TaggedPacket, Usage,
    },
    peer_connection::configuration::interceptor_registry::{
        configure_rtcp_reports, configure_twcc,
    },
    rtcp::payload_feedbacks::{
        full_intra_request::FullIntraRequest, picture_loss_indication::PictureLossIndication,
    },
    rtp::packet::Packet as RtpPacket,
    rtp_transceiver::rtp_sender::{RTCPFeedback, RtpCodecKind},
    sansio::Protocol,
    shared::error::{Error, Result as RtpResult},
};
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};
use tokio::sync::{Notify, watch};
use webrtc::peer_connection::MediaEngine;

/// Assumed until the participant's first reports. Browsers ramp up more slowly than this.
const START: u32 = 2_500_000;
const LEAST: u32 = 100_000;
const MOST: u32 = 10_000_000;
/// Withdraws an earlier limit.
const UNLIMITED: u32 = 100_000_000;
/// A viewer without frames for this long no longer limits its source.
const WATCHING: Duration = Duration::from_secs(2);
/// The least time and packets that tell the path's loss. One report holds far fewer.
const LOSS_TIME: Duration = Duration::from_secs(1);
const LOSS_PACKETS: u32 = 20;
const HEAVY_LOSS: f64 = 0.1;
/// Over which the received rate is measured.
const RATE_TIME: Duration = Duration::from_millis(250);
/// The share of the path's rate to use after congestion.
const REDUCED: f64 = 0.85;
/// Per second, and in bits per second while the path was last full near the estimate.
const GROWTH: f64 = 1.15;
const CAUTIOUS: f64 = 40_000.0;
/// An estimate this far above the rate at which the path was last full means that the path changed.
const PASSED: f64 = 1.15;
/// How long a full queue hides that less is sent.
const DRAIN: Duration = Duration::from_millis(300);
/// Limits travel in RTCP and can be lost.
const REPEAT: Duration = Duration::from_secs(2);
/// Video leaves at this multiple of the estimate, so that a keyframe does not delay its successors.
const PACE: f64 = 2.5;
/// Close to the path's known limit, a keyframe waits here and not in the path's queue, which audio
/// shares.
const TIGHT: f64 = 1.1;
/// After congestion, send less than the estimate so that the queue drains.
const EASED: f64 = 0.5;
const EASE: Duration = Duration::from_secs(1);

pub(super) struct Network {
    /// Bits per second that the path to the participant can carry.
    pub(super) available: watch::Sender<u32>,
    /// Wakes a receiving track to send a lower limit at once.
    pub(super) congested: Notify,
    /// The multiple of the estimate at which video leaves.
    pace: Arc<Mutex<f64>>,
    demand: Mutex<Demand>,
}
#[derive(Default)]
struct Demand {
    viewers: HashMap<String, (Instant, u32)>,
    sent: Option<(Instant, u32)>,
}
impl Default for Network {
    fn default() -> Self {
        Self {
            available: watch::channel(START).0,
            congested: Notify::new(),
            pace: Arc::new(Mutex::new(PACE)),
            demand: Mutex::default(),
        }
    }
}
impl Network {
    /// The rate at which video packets leave, in bits per second.
    pub(super) fn pace(&self) -> f64 {
        f64::from(*self.available.borrow()) * *lock(&self.pace)
    }
    /// Note that a viewer receives this participant's video over a path of this capacity.
    pub(super) fn watched(&self, viewer: &str, available: u32, now: Instant) {
        let mut demand = lock(&self.demand);
        if let Some(entry) = demand.viewers.get_mut(viewer) {
            *entry = (now, available);
        } else {
            demand.viewers.insert(viewer.into(), (now, available));
        }
        // Small corrections wait for the periodic report.
        if demand
            .sent
            .is_none_or(|(_, sent)| available < sent / 100 * 95)
        {
            self.congested.notify_one();
        }
    }
    /// The limit to send to the participant now, set by its slowest viewer.
    pub(super) fn limit(&self, now: Instant) -> Option<u32> {
        let mut demand = lock(&self.demand);
        demand
            .viewers
            .retain(|_, (seen, _)| now.duration_since(*seen) < WATCHING);
        let slowest = demand.viewers.values().map(|(_, available)| *available);
        let limit = match (slowest.min(), demand.sent) {
            (Some(limit), _) => limit,
            (None, Some(_)) => UNLIMITED,
            (None, None) => return None,
        };
        let due = demand.sent.is_none_or(|(at, sent)| {
            limit.abs_diff(sent) > sent / 20 || now.duration_since(at) >= REPEAT
        });
        due.then(|| demand.sent = Some((now, limit)))?;
        Some(limit)
    }
}

/// Retransmission, congestion control and keyframe requests of a call with video.
///
/// The library's own pacer is left out: it queues audio behind large pictures.
pub(super) fn feedback(state: &Arc<State>, engine: &mut MediaEngine) -> RtpResult<Registry> {
    for (typ, parameter) in [("goog-remb", ""), ("nack", ""), ("nack", "pli")] {
        let (typ, parameter) = (typ.into(), parameter.into());
        engine.register_feedback(RTCPFeedback { typ, parameter }, RtpCodecKind::Video);
    }
    let estimator = Estimator::new(&state.network);
    let inbound = Inbound {
        state: Arc::downgrade(state),
        repairs: HashMap::new(),
        received: VecDeque::new(),
        sent: VecDeque::new(),
    };
    let registry = configure_twcc(Registry::new(), engine)?
        .with(
            Slot::CongestionControl,
            CongestionControlBuilder::new(estimator).build(),
        )
        .with(Slot::NackResponder, NackResponderBuilder::new().build())
        .with(INBOUND.into(), inbound)
        .with(REQUESTS.into(), NackGeneratorBuilder::new().build());
    Ok(configure_rtcp_reports(registry))
}

/// Estimates the path's capacity from the delay and loss of the packets sent.
///
/// The delay is judged by the parts of Google congestion control in the media stack. The rate that
/// follows from it is decided here: the stack's own `Gcc` repeats a reduction while the path's queue
/// drains, recovers slowly, and falls to the minimum under a few percent of random loss.
struct Estimator {
    slope: SlopeEstimator,
    overuse: OveruseDetector,
    received: RateCalculator,
    /// Stands for the zero of the participant's clock.
    origin: Instant,
    /// Bits per second.
    target: f64,
    /// What the path delivered when it was last full.
    full: Option<f64>,
    updated: Option<Instant>,
    /// The start of the current loss measurement, then its lost and total packets.
    measured: Option<(Instant, u32, u32)>,
    /// Whether that loss was heavy.
    losing: bool,
    /// When congestion last reduced the target.
    reduced: Option<Instant>,
    available: watch::Sender<u32>,
    pace: Arc<Mutex<f64>>,
}
impl Estimator {
    fn new(network: &Network) -> Self {
        Self {
            slope: SlopeEstimator::new(),
            overuse: OveruseDetector::new(),
            received: RateCalculator::new(RATE_TIME),
            origin: Instant::now(),
            target: START.into(),
            full: None,
            updated: None,
            measured: None,
            losing: false,
            reduced: None,
            available: network.available.clone(),
            pace: Arc::clone(&network.pace),
        }
    }
    fn delayed(&mut self, now: Instant, received: f64) {
        let eased = self.reduced.map(|at| now.duration_since(at));
        // The full queue first delivers at the rate of the path, then at the eased sending rate,
        // which says nothing about the path.
        if eased.is_some_and(|eased| (DRAIN..EASE + RATE_TIME).contains(&eased)) {
            return;
        }
        let target = received * REDUCED;
        if target < self.target {
            self.target = target;
            self.full = Some(received);
            if eased.is_none_or(|eased| eased >= DRAIN) {
                self.reduced = Some(now);
            }
        }
    }
    fn grow(&mut self, received: f64, elapsed: Duration) {
        let seconds = elapsed.as_secs_f64().min(1.0);
        let near = |full: f64| (full * REDUCED..full * PASSED).contains(&self.target);
        let target = if self.full.is_some_and(near) {
            self.target + CAUTIOUS * seconds
        } else {
            self.target * GROWTH.powf(seconds)
        };
        // Traffic far below the estimate does not confirm it.
        self.target = target.min(self.target.max(received * 1.5));
    }
    /// A path with a short queue shows congestion by loss alone.
    fn lost(&mut self, now: Instant, reports: &[PacketReport]) {
        let (start, mut lost, mut total) = self.measured.unwrap_or((now, 0, 0));
        for report in reports {
            total += 1;
            lost += u32::from(!report.arrived);
        }
        if now.duration_since(start) < LOSS_TIME || total < LOSS_PACKETS {
            self.measured = Some((start, lost, total));
            return;
        }
        self.measured = None;
        let share = f64::from(lost) / f64::from(total);
        self.losing = share > HEAVY_LOSS;
        if self.losing {
            self.target *= 1.0 - share / 2.0;
        }
    }
}
impl BandwidthEstimator for Estimator {
    fn on_reports(&mut self, now: Instant, reports: &[PacketReport]) {
        let mut usage = self.overuse.usage();
        let mut last = None;
        for report in reports {
            // Reports come in bursts, so the rate is measured on the participant's clock.
            if let Some(arrival) = report.arrival {
                last = Some(self.origin + arrival);
                self.received.add(self.origin + arrival, report.size);
            }
            if let Some(trend) = self.slope.accumulate(report) {
                usage = self.overuse.update(trend.at, trend.estimate_ms);
            }
        }
        let elapsed = self.updated.replace(now).map(|at| now.duration_since(at));
        if let Some(received) = last.and_then(|last| self.received.rate_bits_per_second(last)) {
            match usage {
                Usage::Over => self.delayed(now, received),
                Usage::Normal if !self.losing => {
                    self.grow(received, elapsed.unwrap_or_default());
                }
                Usage::Normal | Usage::Under => (),
            }
        }
        self.lost(now, reports);
        self.target = self.target.clamp(LEAST.into(), MOST.into());
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "the target stays within the bounds above"
        )]
        self.available.send_replace(self.target as u32);
        let near = |full: f64| self.target < full * PASSED;
        *lock(&self.pace) = if self.reduced.is_some_and(|at| now.duration_since(at) < EASE) {
            EASED
        } else if self.full.is_some_and(near) {
            TIGHT
        } else {
            PACE
        };
    }
    fn target_bitrate(&self) -> f64 {
        self.target
    }
}

/// Behind the reports on arrived packets. A browser measures its own path with retransmissions that
/// carry nothing, and slows down when they seem lost.
const INBOUND: usize = 10_300;
/// The usual place of retransmission requests is ahead of those reports.
const REQUESTS: usize = 10_600;

/// The original stream of a retransmission stream.
struct Repair {
    payload_type: u8,
    ssrc: u32,
    original: u8,
}
impl Repair {
    /// Restore the packet inside a retransmission (RFC 4588 §4). A probe carries none.
    fn restore(&self, packet: &mut RtpPacket) -> bool {
        let Some(&[high, low]) = packet.payload.first_chunk() else {
            return false;
        };
        packet.payload = packet.payload.slice(2..);
        packet.header.sequence_number = u16::from_be_bytes([high, low]);
        packet.header.ssrc = self.ssrc;
        packet.header.payload_type = self.original;
        packet.header.padding = false;
        true
    }
}

/// Handles what the media stack leaves out of its inbound path.
///
/// - Retransmissions are restored before loss detection, which otherwise requests the same packet
///   for seconds. webrtc-rs/rtc#436 does so for 0.22.
/// - The participant's keyframe requests reach the source of the video it watches.
struct Inbound {
    state: Weak<State>,
    /// By the SSRC of the retransmission stream.
    repairs: HashMap<u32, Repair>,
    received: VecDeque<TaggedPacket>,
    sent: VecDeque<TaggedPacket>,
}
impl Inbound {
    fn requested(&self, packets: &[Box<dyn rtc::rtcp::Packet>]) {
        let Some(state) = self.state.upgrade() else {
            return;
        };
        for packet in packets {
            let packet = packet.as_any();
            if let Some(request) = packet.downcast_ref::<PictureLossIndication>() {
                state.keyframe_requested(request.media_ssrc);
            } else if let Some(request) = packet.downcast_ref::<FullIntraRequest>() {
                for entry in &request.fir {
                    state.keyframe_requested(entry.ssrc);
                }
            }
        }
    }
}
impl Protocol<TaggedPacket, TaggedPacket, ()> for Inbound {
    type Rout = TaggedPacket;
    type Wout = TaggedPacket;
    type Eout = ();
    type Error = Error;
    type Time = Instant;

    fn handle_read(&mut self, mut message: TaggedPacket) -> RtpResult<()> {
        match &mut message.message.packet {
            Packet::Rtp(packet) => {
                if let Some(repair) = self.repairs.get(&packet.header.ssrc)
                    && repair.payload_type == packet.header.payload_type
                    && !repair.restore(packet)
                {
                    return Ok(());
                }
            }
            Packet::Rtcp(packets) => self.requested(packets),
            _ => (),
        }
        self.received.push_back(message);
        Ok(())
    }
    fn poll_read(&mut self) -> Option<Self::Rout> {
        self.received.pop_front()
    }
    fn handle_write(&mut self, message: TaggedPacket) -> RtpResult<()> {
        self.sent.push_back(message);
        Ok(())
    }
    fn poll_write(&mut self) -> Option<Self::Wout> {
        self.sent.pop_front()
    }
}
impl Interceptor for Inbound {
    fn bind_remote_stream(&mut self, info: &StreamInfo) {
        self.unbind_remote_stream(info);
        if let Some((ssrc, payload_type)) = info.ssrc_rtx.zip(info.payload_type_rtx) {
            let repair = Repair {
                payload_type,
                ssrc: info.ssrc,
                original: info.payload_type,
            };
            self.repairs.insert(ssrc, repair);
        }
    }
    fn unbind_remote_stream(&mut self, info: &StreamInfo) {
        self.repairs.retain(|_, repair| repair.ssrc != info.ssrc);
    }
    fn bind_local_stream(&mut self, _: &StreamInfo) {}
    fn unbind_local_stream(&mut self, _: &StreamInfo) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use rtc::rtcp::transport_feedbacks::cc_feedback_report::Ecn;

    #[test]
    fn the_slowest_viewer_limits_the_source() {
        let network = Network::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        // Nobody watches, for instance when only an agent receives the video.
        assert_eq!(network.limit(start), None);
        network.watched("bob", 2_000_000, start);
        network.watched("carol", 800_000, start);
        assert_eq!(network.limit(start), Some(800_000));
        // Unchanged and small differences are not repeated before their time.
        network.watched("carol", 820_000, at(500));
        assert_eq!(network.limit(at(500)), None);
        network.watched("carol", 400_000, at(600));
        assert_eq!(network.limit(at(600)), Some(400_000));
        network.watched("bob", 2_000_000, at(2500));
        assert_eq!(network.limit(at(2700)), Some(2_000_000));
        // The limit is withdrawn once the last viewer has left, and repeated.
        assert_eq!(network.limit(at(4600)), Some(UNLIMITED));
        assert_eq!(network.limit(at(5000)), None);
        assert_eq!(network.limit(at(6600)), Some(UNLIMITED));
    }

    fn estimate(lost: impl Fn(u16) -> bool) -> u32 {
        let network = Network::default();
        let mut estimator = Estimator::new(&network);
        let start = Instant::now();
        // 200 packets of 1200 bytes each second for 30 seconds, reported every 50 ms.
        for report in 0..600_u16 {
            let reports: Vec<_> = (0..10)
                .map(|n| {
                    let id = report * 10 + n;
                    let sent = Duration::from_millis(5 * u64::from(id));
                    let arrived = !lost(id);
                    PacketReport {
                        ssrc: 1,
                        id: id.into(),
                        rtp_sequence_number: id,
                        is_twcc: true,
                        twcc_sequence_number: id,
                        size: 1200,
                        arrived,
                        departure: start + sent,
                        arrival: arrived.then_some(sent),
                        ecn: Ecn::default(),
                    }
                })
                .collect();
            let now = start + Duration::from_millis(50 * (u64::from(report) + 1));
            estimator.on_reports(now, &reports);
        }
        *network.available.borrow()
    }

    #[test]
    fn a_few_lost_packets_do_not_reduce_the_estimate() {
        // Unevenly spread: some reports lose 20 or 30 percent, others nothing.
        let scattered = |every: u32| {
            move |id: u16| (u32::from(id).wrapping_mul(2_654_435_761) >> 16) & 1023 < 1024 / every
        };
        assert!(estimate(|_| false) >= START);
        assert!(estimate(scattered(20)) >= START);
        assert!(estimate(scattered(3)) < START / 4);
    }

    #[test]
    fn a_retransmission_becomes_the_packet_it_repairs() {
        let repair = Repair {
            payload_type: 97,
            ssrc: 1,
            original: 96,
        };
        let mut packet = RtpPacket::default();
        packet.header.ssrc = 2;
        packet.header.payload_type = 97;
        packet.header.sequence_number = 9;
        packet.header.timestamp = 3000;
        packet.payload = vec![1, 2, 0xaa].into();
        assert!(repair.restore(&mut packet));
        let header = &packet.header;
        assert_eq!((header.ssrc, header.payload_type), (1, 96));
        assert_eq!((header.sequence_number, header.timestamp), (0x0102, 3000));
        assert_eq!(packet.payload[..], [0xaa]);
        // A bandwidth probe repairs nothing.
        packet.payload = vec![1].into();
        assert!(!repair.restore(&mut packet));
    }
}

use super::{Events, RtpVoiceBackendOptions, lock, transport::Sockets};
use aiortp::{audio::Concealer, dtmf, sender::Sender, session::AudioSession};
use roomkit::ChannelError;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::net::UdpSocket as Socket;
use uuid::Uuid;

mod codec;
mod options;
pub use options::SipAudioOptions;
pub(crate) mod control;
mod receive;
use codec::{Decoder, Encoder};
use control::Reports;

const DIGITS: &str = "0123456789*#ABCD";
const CN: u8 = 13;

#[derive(Clone, Copy)]
pub(super) struct Format {
    audio: u8,
    telephone: u8,
    clock_rate: u32,
    sip_session: bool,
    options: SipAudioOptions,
}

// RFC 3551 section 4.5.2 keeps G.722 timestamps at 8 kHz for 16 kHz audio.
pub(super) fn pcm_rate(pt: u8, clock_rate: u32) -> u32 {
    if pt == 9 { 16_000 } else { clock_rate }
}

impl Format {
    pub(super) fn sample_rate(self) -> u32 {
        pcm_rate(self.audio, self.clock_rate)
    }

    #[cfg(feature = "sip")]
    pub(super) fn sip(
        pt: u8,
        dtmf: Option<u8>,
        options: SipAudioOptions,
    ) -> Result<Self, ChannelError> {
        let mut format = Self::new(&RtpVoiceBackendOptions {
            payload_type: pt,
            dtmf_payload_type: dtmf.unwrap_or(101),
            ..Default::default()
        })?;
        // 255 is outside the seven-bit RTP payload type field.
        format.telephone = dtmf.unwrap_or(u8::MAX);
        if dtmf == Some(options.cn_payload_type) {
            return Err("SIP payload collision".into());
        }
        format.options = options;
        format.sip_session = true;
        Ok(format)
    }

    pub(super) fn new(options: &RtpVoiceBackendOptions) -> Result<Self, ChannelError> {
        if options.payload_type == 9 && options.clock_rate != 8000 {
            return Err("G.722 requires an 8000 Hz RTP clock".into());
        }
        let telephone = options.dtmf_payload_type;
        if telephone > 127 || telephone == CN || telephone == options.payload_type {
            return Err("invalid RTP telephone-event payload type".into());
        }
        if !(50..=192_000).contains(&options.clock_rate) {
            return Err("invalid RTP clock rate".into());
        }
        Ok(Self {
            audio: options.payload_type,
            telephone,
            clock_rate: options.clock_rate,
            sip_session: false,
            options: SipAudioOptions::direct(),
        })
    }
}

struct Output {
    sockets: Sockets,
    sender: Sender,
    encoder: Encoder,
    digit_ts: u32,
    sent_until: Option<Instant>,
    silence: Option<Instant>,
    silence_ticks: u32,
}

impl Output {
    fn packet(&mut self, pt: u8, data: Vec<u8>, ts: u32, marker: bool) -> Result<(), ChannelError> {
        let packet = self.sender.prepare(pt, data, ts, marker)?;
        self.sockets.media.send(&packet)?;
        if let Some(previous) = self.sender.duplicate() {
            // Failure of the redundant send must not reuse the sequence number.
            drop(self.sockets.media.send(previous));
        }
        self.sender.sent(packet)?;
        Ok(())
    }
}

pub(super) struct Transport {
    format: Format,
    output: Mutex<Option<Output>>,
    #[cfg(feature = "sip")]
    pub(super) last_media: Mutex<Option<tokio::time::Instant>>,
}

impl Transport {
    pub(super) fn open(
        format: Format,
        sockets: Sockets,
        interval: Duration,
    ) -> Result<(Arc<Self>, Receiver), ChannelError> {
        let id = Uuid::new_v4();
        let (ssrc, seq, _, &[a, b, c, d, ..]) = id.as_fields();
        let mut sender = Sender::new(
            ssrc,
            seq,
            u32::from_be_bytes([a, b, c, d]),
            false,
            format.options.duplicate_tx,
        );
        sender.increment = format.clock_rate / 50;
        let output = Output {
            sockets: Sockets {
                media: sockets.media.try_clone()?,
                control: sockets.control.try_clone()?,
            },
            sender,
            encoder: Encoder::new(format.audio)?,
            digit_ts: 0,
            sent_until: None,
            silence: None,
            silence_ticks: 0,
        };
        let transport = Arc::new(Self {
            format,
            output: Mutex::new(Some(output)),
            #[cfg(feature = "sip")]
            last_media: Mutex::default(),
        });
        let receiver = Receiver {
            media: Socket::from_std(sockets.media)?,
            reports: Reports::new(ssrc, interval, sockets.control)?,
            transport: Arc::clone(&transport),
            session: AudioSession::new(
                format.options.jitter_capacity,
                format.options.jitter_prefetch,
                format.options.skip_audio_gaps,
                format.telephone,
                format.options.cn_payload_type,
            )
            .ok_or("invalid RTP jitter configuration")?,
            playout: receive::playout(format),
            noise: None,
            loss: receive::Loss::default(),
            decoder: Decoder::new(format.audio)?,
            concealer: Concealer::new(format.sample_rate(), 60),
            origin: Instant::now(),
        };
        Ok((transport, receiver))
    }
    #[cfg(feature = "sip")]
    pub(super) fn payloads(&self) -> (u8, Option<u8>) {
        let pt = self.format.telephone;
        (self.format.audio, (pt != u8::MAX).then_some(pt))
    }

    #[cfg(feature = "sip")]
    pub(super) fn retarget(
        &self,
        peer: std::net::SocketAddr,
    ) -> Result<std::net::SocketAddr, ChannelError> {
        // The receive handles are clones of the same connected UDP sockets.
        // Keep the bound ports, codec history and media clock across an update.
        let guard = lock(&self.output);
        let sockets = &guard.as_ref().ok_or("RTP session has ended")?.sockets;
        Ok(sockets.retarget(peer)?)
    }

    pub(super) fn close(&self) {
        if let Some(output) = lock(&self.output).take() {
            control::bye(&output.sockets.control, output.sender.ssrc);
        }
    }
    pub(super) fn paced(&self) -> bool {
        self.format.sip_session
    }
    pub(super) fn frame_bytes(&self) -> usize {
        2 * (self.format.sample_rate() as usize / 50)
    }
    pub(super) fn audio(&self, pcm: &[u8]) -> Result<(), ChannelError> {
        if pcm.is_empty() {
            return Ok(());
        }
        let mut guard = lock(&self.output);
        let out = guard.as_mut().ok_or("RTP session has ended")?;
        let bytes = out.encoder.encode(pcm)?;
        if self.format.audio == 9 {
            // At 64 kbit/s each encoded octet represents one RTP tick,
            // even for a short last packet or a synchronous write.
            out.sender.increment = u32::try_from(bytes.len())?;
        }
        let marker = self.format.options.cn
            && out
                .silence
                .is_some_and(|t| t.elapsed() >= Duration::from_millis(40));
        // The SIP pacer can send ahead. Only add the part of a real pause
        // not already covered by transmitted PCM. Comfort noise has its own clock.
        let mut timestamp = out.sender.timestamp;
        let next = if self.format.sip_session && !self.format.options.cn {
            let (gap, end) = sip_clock(out.sent_until, Instant::now());
            timestamp = timestamp.wrapping_add(gap);
            Some(end)
        } else {
            None
        };
        out.packet(self.format.audio, bytes, timestamp, marker)?;
        out.sent_until = next;
        out.sender.timestamp = timestamp;
        if self.format.options.cn {
            out.silence = Some(Instant::now());
            out.silence_ticks = 0;
        }
        out.sender.advance();
        Ok(())
    }

    fn silence_tick(&self) {
        let mut guard = lock(&self.output);
        let Some(out) = guard.as_mut() else { return };
        let Some(last) = out.silence else { return };
        let ticks = u32::try_from(last.elapsed().as_millis() / 20).unwrap_or(u32::MAX);
        let previous = out.silence_ticks;
        if ticks < 2 || ticks <= previous {
            return;
        }
        // Send one SID at the start of a pause, then refresh every three seconds.
        let increment = self.format.clock_rate / 50;
        // A delayed timer may skip the exact tick of a refresh.
        if previous == 0 || (ticks - 2) / 150 > (previous - 2) / 150 {
            drop(out.packet(
                self.format.options.cn_payload_type,
                vec![70],
                out.sender.timestamp,
                false,
            ));
        }
        out.sender.timestamp = out
            .sender
            .timestamp
            .wrapping_add(increment.wrapping_mul(ticks - previous));
        out.silence_ticks = ticks;
    }

    pub(super) fn digit(&self, digit: char, ms: u32) -> Result<(), ChannelError> {
        if self.format.telephone == u8::MAX {
            return Err("telephone-event was not negotiated".into());
        }
        let code = DIGITS
            .find(digit)
            .and_then(|n| u8::try_from(n).ok())
            .ok_or("invalid DTMF digit")?;
        if ms == 0 {
            return Err("invalid DTMF duration".into());
        }
        let events = dtmf::packets(code, ms, 10, self.format.clock_rate)
            .ok_or("DTMF duration exceeds one event")?;
        let mut guard = lock(&self.output);
        let out = guard.as_mut().ok_or("RTP session has ended")?;
        let ts = out.digit_ts;
        // A new press must differ from all three copies of the preceding end.
        out.digit_ts = ts.wrapping_add((ms + 50) * self.format.clock_rate / 1000);
        for (marker, event) in events {
            out.packet(self.format.telephone, event.encode().to_vec(), ts, marker)?;
        }
        Ok(())
    }
}

pub(super) struct Receiver {
    media: Socket,
    reports: Reports,
    transport: Arc<Transport>,
    session: AudioSession,
    decoder: Decoder,
    concealer: Concealer,
    loss: receive::Loss,
    playout: Option<aiortp::playout::Playout>,
    noise: Option<(u8, aiortp::audio::Noise)>,
    origin: Instant,
}

// All negotiated SIP codecs use an 8 kHz RTP clock and 20 ms packets.
fn sip_clock(previous: Option<Instant>, now: Instant) -> (u32, Instant) {
    let end = previous.unwrap_or(now);
    let elapsed = now.saturating_duration_since(end);
    let gap = if elapsed > Duration::from_millis(100) {
        let ticks = (elapsed.as_nanos() + 62_500) / 125_000;
        u32::try_from(ticks & u128::from(u32::MAX)).unwrap_or_default()
    } else {
        0
    };
    (gap, now.max(end) + Duration::from_millis(20))
}

#[test]
fn sip_clock_counts_only_uncovered_silence() {
    let now = Instant::now();
    let mut end = None;
    for _ in 0..10 {
        let (gap, next) = sip_clock(end, now);
        assert_eq!(gap, 0);
        end = Some(next);
    }
    assert_eq!(sip_clock(end, now + Duration::from_millis(180)).0, 0);
    assert_eq!(sip_clock(end, now + Duration::from_millis(250)).0, 0);
    assert_eq!(sip_clock(end, now + Duration::from_millis(500)).0, 2400);
}

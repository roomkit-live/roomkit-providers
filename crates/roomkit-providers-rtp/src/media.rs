use super::{Events, RtpVoiceBackendOptions, lock, transport::Sockets};
use aiortp::{
    audio::Concealer,
    dtmf,
    rtp::Packet,
    sender::Sender,
    session::{AudioKind, AudioSession},
};
use roomkit::{
    ChannelError,
    voice::{DtmfEvent, VoiceSession, VoiceSessionState},
};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::net::UdpSocket as Socket;
use uuid::Uuid;

mod codec;
pub(crate) mod control;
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
    pub(super) fn sip(pt: u8, dtmf: Option<u8>) -> Result<Self, ChannelError> {
        let mut format = Self::new(&RtpVoiceBackendOptions {
            payload_type: pt,
            dtmf_payload_type: dtmf.unwrap_or(101),
            ..Default::default()
        })?;
        // 255 is outside the seven-bit RTP payload type field.
        format.telephone = dtmf.unwrap_or(u8::MAX);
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
        })
    }
}

struct Output {
    sockets: Sockets,
    sender: Sender,
    encoder: Encoder,
    digit_ts: u32,
}

impl Output {
    fn packet(&mut self, pt: u8, data: Vec<u8>, ts: u32, marker: bool) -> Result<(), ChannelError> {
        let packet = self.sender.prepare(pt, data, ts, marker)?;
        self.sockets.media.send(&packet)?;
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
        let mut sender = Sender::new(ssrc, seq, u32::from_be_bytes([a, b, c, d]), false, false);
        sender.increment = format.clock_rate / 50;
        let output = Output {
            sockets: Sockets {
                media: sockets.media.try_clone()?,
                control: sockets.control.try_clone()?,
            },
            sender,
            encoder: Encoder::new(format.audio)?,
            digit_ts: 0,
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
            session: if format.sip_session {
                AudioSession::new(32, 0, true, format.telephone, CN)
            } else {
                AudioSession::new(16, 4, false, format.telephone, CN)
            }
            .ok_or("invalid RTP jitter configuration")?,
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
    pub(super) fn retarget(&self, peer: std::net::SocketAddr) -> Result<(), ChannelError> {
        // The receive handles are clones of the same connected UDP sockets.
        // Keep the bound ports, codec history and media clock across an update.
        let guard = lock(&self.output);
        let sockets = &guard.as_ref().ok_or("RTP session has ended")?.sockets;
        let previous = sockets.media.peer_addr()?;
        if peer != previous
            && let Err(error) = sockets.connect(peer)
        {
            sockets.connect(previous)?;
            return Err(error.into());
        }
        Ok(())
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
        out.packet(self.format.audio, bytes, out.sender.timestamp, false)?;
        out.sender.advance();
        Ok(())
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
    origin: Instant,
}

impl Receiver {
    pub(super) async fn run(mut self, call: Arc<VoiceSession>, events: Arc<Events>) {
        let mut buffer = vec![0; 65536];
        let mut control = vec![0; 65536];
        // A callback may close its own session while more packets are ready.
        // Task cancellation alone only takes effect at a suspension point.
        while call.state() != VoiceSessionState::Ended {
            tokio::select! {
                result=self.media.recv(&mut buffer)=>{
                    if let Ok(n)=result && let Some(data)=buffer.get(..n){
                        self.receive(data,&call,&events).await;
                    }
                }
                result=self.reports.socket.recv(&mut control)=>{
                    if let Ok(n)=result && let Some(data)=control.get(..n){
                        self.reports.receive(data);
                    }
                }
                ()=tokio::time::sleep_until(self.reports.next)=>{
                    self.reports.send(&self.transport,&mut self.session.source);
                }
            }
        }
    }

    async fn receive(&mut self, data: &[u8], call: &Arc<VoiceSession>, events: &Events) {
        let Ok(packet) = Packet::parse(data) else {
            return;
        };
        let format = self.transport.format;
        if ![format.audio, format.telephone, CN].contains(&packet.payload_type) {
            return;
        }
        let ticks =
            self.origin.elapsed().as_nanos() * u128::from(format.clock_rate) / 1_000_000_000;
        let previous = self.session.source.ssrc;
        let Ok(output) = self.session.receive(
            &packet,
            u32::try_from(ticks & u128::from(u32::MAX)).unwrap_or_default(),
        ) else {
            return;
        };
        #[cfg(feature = "sip")]
        if format.sip_session {
            *lock(&self.transport.last_media) = Some(tokio::time::Instant::now());
        }
        if previous.is_some_and(|ssrc| ssrc != packet.ssrc) {
            self.decoder.reset();
            self.concealer = Concealer::new(format.sample_rate(), 60);
        }
        if let Some(frame) = output.frame {
            self.frame(frame, call, events).await;
        }
        if let AudioKind::Telephone(Some(event)) = output.kind {
            let digit = DIGITS.chars().nth(usize::from(event.code)).unwrap_or('?');
            let ms = f64::from(event.duration) * 1000.0 / f64::from(format.clock_rate);
            for callback in events.digits.snapshot() {
                if call.state() == VoiceSessionState::Ended {
                    return;
                }
                callback(Arc::clone(call), DtmfEvent::new(digit.to_string(), ms));
            }
        }
    }

    async fn frame(
        &mut self,
        frame: aiortp::jitter::Frame,
        call: &Arc<VoiceSession>,
        events: &Events,
    ) {
        let Some(pcm) = self.decoder.decode(&frame.data) else {
            return;
        };
        // Never allocate unbounded silence for an arbitrary sequence jump.
        if frame.lost > 0 {
            let count = frame
                .lost
                .saturating_mul(self.concealer.frame_samples())
                .min(self.transport.format.sample_rate() as usize);
            if count > 0 {
                deliver(events, call, self.concealer.conceal(count)).await;
            }
        }
        self.concealer.update(&pcm);
        deliver(events, call, pcm).await;
    }
}

async fn deliver(events: &Events, call: &Arc<VoiceSession>, pcm: Vec<u8>) {
    let data = bytes::Bytes::from(pcm);
    for callback in events.audio.snapshot() {
        if call.state() == VoiceSessionState::Ended {
            return;
        }
        if callback(Arc::clone(call), data.clone()).await.is_err() {
            tracing::warn!("RTP audio callback failed");
        }
    }
}

use super::{DIGITS, Events, Format, Receiver};
use aiortp::{
    audio::{Concealer, Noise},
    playout::{Output, Playout},
    rtp::Packet,
    session::AudioKind,
};
use roomkit::voice::DtmfEvent;
use roomkit::voice::{VoiceSession, VoiceSessionState};
use std::{sync::Arc, time::Duration};

pub(super) fn playout(format: Format) -> Option<Playout> {
    if !format.options.playout {
        return None;
    }
    let rate = format.sample_rate();
    Playout::new(
        rate / 50,
        rate,
        format.clock_rate,
        format.options.playout_max_delay_ms,
        if format.options.plc { 60 } else { 0 },
        0.0,
    )
}

impl Receiver {
    fn tick(&mut self) -> Option<Vec<u8>> {
        let now = self.origin.elapsed().as_secs_f64();
        let history = self.concealer.frame_samples() > 0 && self.transport.format.options.plc;
        let (_, output) = self.playout.as_mut()?.tick(now, history)?;
        let samples = (self.transport.format.sample_rate() / 50) as usize;
        match output {
            Output::Decode(data) => {
                let pcm = self.decoder.decode(&data)?;
                self.concealer.update(&pcm);
                Some(pcm)
            }
            Output::Conceal => Some(self.concealer.conceal(samples)),
            Output::Noise(level) => {
                if self.noise.as_ref().is_none_or(|(last, _)| *last != level) {
                    self.noise = Some((
                        level,
                        Noise::new(
                            i32::from(level),
                            u64::from(self.session.source.ssrc.unwrap_or(1)),
                        ),
                    ));
                }
                Some(self.noise.as_mut()?.1.generate(samples))
            }
        }
    }

    pub(crate) async fn run(mut self, call: Arc<VoiceSession>, events: Arc<Events>) {
        let mut buffer = vec![0; 65536];
        let mut control = vec![0; 65536];
        let mut clock = tokio::time::interval(Duration::from_millis(20));
        clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let timed = self.playout.is_some() || self.transport.format.options.cn;
        // A callback may close its own session while more packets are ready.
        // Task cancellation alone only takes effect at a suspension point.
        while call.state() != VoiceSessionState::Ended {
            tokio::select! {
                _=clock.tick(), if timed=>{
                    if self.transport.format.options.cn { self.transport.silence_tick(); }
                    if let Some(pcm)=self.tick(){ deliver(&events,&call,pcm).await; }
                }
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
        if ![
            format.audio,
            format.telephone,
            format.options.cn_payload_type,
        ]
        .contains(&packet.payload_type)
        {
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
            *crate::lock(&self.transport.last_media) = Some(tokio::time::Instant::now());
        }
        if previous.is_some_and(|ssrc| ssrc != packet.ssrc) {
            self.decoder.reset();
            self.noise = None;
            if let Some(playout) = self.playout.as_mut() {
                playout.reset();
            }
            self.concealer = Concealer::new(format.sample_rate(), 60);
        }
        if let Some(frame) = output.frame {
            self.frame(frame, call, events).await;
        }
        if let Some(playout) = self.playout.as_mut() {
            match output.kind {
                AudioKind::ComfortNoise { level, timestamp } => playout.set_cn(level, timestamp),
                AudioKind::Telephone(_) => playout.suppress(),
                AudioKind::Media => {}
            }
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
        if let Some(playout) = self.playout.as_mut() {
            playout.put(
                frame.timestamp,
                frame.data,
                self.origin.elapsed().as_secs_f64(),
            );
            return;
        }
        let Some(pcm) = self.decoder.decode(&frame.data) else {
            return;
        };
        // Never allocate unbounded silence for an arbitrary sequence jump.
        if self.transport.format.options.plc && frame.lost > 0 {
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

//! Bridge device callbacks to RoomKit without running application code on a device thread.
use super::{
    delivery::{self, Capture, Listener, Observers, Playback, Recipient},
    lock,
    options::LocalAudioOptions,
    speaker::Speaker,
};
use bytes::Bytes;
use roomkit::{ChannelError, voice::VoiceSession};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{mpsc, watch},
    task::JoinHandle,
};

struct Peer {
    session: Arc<VoiceSession>,
    active: Arc<AtomicBool>,
    muted: bool,
    gated: bool,
    speaker: Speaker,
    source: Option<super::shared::Subscription>,
    echo: Option<Arc<super::echo::EchoStream>>,
}
impl Peer {
    fn recipient(&self) -> Recipient {
        Recipient(
            Arc::clone(&self.session),
            Arc::clone(&self.active),
            self.echo.clone(),
        )
    }
    /// Muted, gated or half-duplex, the session hears nothing and its canceller goes on:
    /// paused, it would let the next response through (RFC §12.3.4).
    fn listener(&self, open: bool) -> Option<Listener> {
        Listener::new(self.recipient(), open && !self.muted && !self.gated)
    }
}

struct State {
    peers: Vec<Peer>,
    owner: Option<Arc<VoiceSession>>,
    failed: bool,
}
impl State {
    fn playing(&self) -> bool {
        self.peers.iter().any(|p| p.speaker.playing)
    }
    fn output_peer(&mut self) -> Option<&mut Peer> {
        let current = self.owner.as_ref().and_then(|owner| {
            self.peers
                .iter()
                .position(|p| Arc::ptr_eq(&p.session, owner) && p.speaker.pending())
        });
        let index = current
            .or_else(|| self.peers.iter().position(|p| p.speaker.pending()))
            .unwrap_or(0);
        let peer = self.peers.get_mut(index)?;
        self.owner = Some(Arc::clone(&peer.session));
        Some(peer)
    }
}
pub(super) struct Media {
    pub(super) input_rate: u32,
    pub(super) output_rate: u32,
    half_duplex: bool,
    aec: Option<Arc<dyn roomkit::voice::AecProvider>>,
    prebuffer: Duration,
    state: Mutex<State>,
    capture: mpsc::Sender<Capture>,
    playback: mpsc::Sender<Playback>,
    dropped_input: AtomicU64,
    dropped_playback_notifications: AtomicU64,
    failure: watch::Sender<bool>,
    observers: Arc<Observers>,
}

impl Media {
    pub(super) fn new(
        input_rate: u32,
        output_rate: u32,
        options: &LocalAudioOptions,
        observers: Arc<Observers>,
    ) -> (Arc<Self>, JoinHandle<()>) {
        let (capture, input) = mpsc::channel(64);
        let (playback, output) = mpsc::channel(64);
        let (failure, mut failed) = watch::channel(false);
        let media = Arc::new(Self {
            input_rate,
            output_rate,
            aec: options.aec.clone(),
            half_duplex: options.mute_mic_during_playback,
            prebuffer: Duration::from_millis(u64::from(options.rt_prebuffer_ms)),
            state: Mutex::new(State {
                peers: Vec::new(),
                owner: None,
                failed: false,
            }),
            capture,
            playback,
            dropped_input: AtomicU64::new(0),
            dropped_playback_notifications: AtomicU64::new(0),
            failure,
            observers: Arc::clone(&observers),
        });
        let weak = Arc::downgrade(&media);
        let worker = tokio::spawn(async move {
            let delivery = async {
                tokio::join!(
                    delivery::capture(input, &observers, std::sync::Weak::clone(&weak)),
                    delivery::playback(output, &observers, output_rate)
                );
            };
            tokio::select! {
                biased;
                _=failed.changed()=>{if let Some(media)=weak.upgrade(){media.notify_failure();}},
                ()=delivery=>{},
            }
        });
        (media, worker)
    }

    pub(super) fn attach(&self, session: Arc<VoiceSession>) -> Result<Recipient, ChannelError> {
        let mut state = lock(&self.state);
        if state.failed {
            return Err("local audio device disconnected".into());
        }
        if state.peers.iter().any(|p| p.session.id == session.id) {
            return Err("local audio session already attached".into());
        }
        lock(&session.metadata).extend([
            ("transport_sample_rate".to_owned(), self.input_rate.into()),
            (
                "transport_output_sample_rate".to_owned(),
                self.output_rate.into(),
            ),
        ]);
        let echo = self
            .aec
            .as_ref()
            .map(|engine| {
                super::echo::EchoStream::new(
                    Arc::clone(engine),
                    session.id.clone(),
                    self.input_rate,
                    self.output_rate,
                )
                .map(Arc::new)
            })
            .transpose()?;
        let peer = Peer {
            echo,
            session,
            active: Arc::new(AtomicBool::new(true)),
            muted: false,
            gated: false,
            source: None,
            speaker: Speaker::new(self.output_rate, self.prebuffer),
        };
        let recipient = peer.recipient();
        state.peers.push(peer);
        Ok(recipient)
    }
    pub(super) fn detach(
        &self,
        session: &VoiceSession,
        generation: Option<&Arc<AtomicBool>>,
    ) -> bool {
        let mut state = lock(&self.state);
        let removed = state
            .peers
            .iter()
            .position(|p| {
                std::ptr::eq(p.session.as_ref(), session)
                    && generation.is_none_or(|g| Arc::ptr_eq(&p.active, g))
            })
            .map(|i| state.peers.remove(i));
        if let Some(peer) = &removed {
            peer.active.store(false, Ordering::Release);
            if state
                .owner
                .as_ref()
                .is_some_and(|s| Arc::ptr_eq(s, &peer.session))
            {
                state.owner = None;
            }
        }
        let empty = state.peers.is_empty();
        drop(state);
        if let Some(echo) = removed.and_then(|peer| peer.echo) {
            echo.end();
        }
        empty
    }
    pub(super) fn shutdown(&self) {
        let peers = {
            let mut state = lock(&self.state);
            state.owner = None;
            std::mem::take(&mut state.peers)
        };
        for peer in peers {
            peer.active.store(false, Ordering::Release);
            if let Some(echo) = peer.echo {
                echo.end();
            }
        }
    }
    pub(super) fn failures(&self) -> watch::Receiver<bool> {
        self.failure.subscribe()
    }
    pub(super) fn fail(&self) {
        lock(&self.state).failed = true;
        self.failure.send_replace(true);
    }
    fn notify_failure(&self) {
        let sessions: Vec<_> = lock(&self.state)
            .peers
            .iter()
            .map(Peer::recipient)
            .collect();
        for Recipient(session, active, _) in sessions {
            if active.load(Ordering::Acquire) {
                for callback in self.observers.disconnect.snapshot() {
                    callback(Arc::clone(&session));
                }
            }
        }
    }
    pub(super) fn capture(&self, data: Bytes, age: Option<Duration>) {
        let state = lock(&self.state);
        if state.failed {
            return;
        }
        let open = !(self.half_duplex && state.playing());
        let listeners: Vec<_> = state
            .peers
            .iter()
            .filter_map(|peer| peer.listener(open))
            .collect();
        drop(state);
        self.enqueue(listeners, data, age);
    }
    pub(super) fn enqueue(&self, listeners: Vec<Listener>, data: Bytes, age: Option<Duration>) {
        if !listeners.is_empty() {
            self.hand_over(Capture::Microphone(listeners, data, age));
        }
    }
    fn hand_over(&self, event: Capture) {
        use mpsc::error::TrySendError::{Closed, Full};
        if let Err(Full(lost) | Closed(lost)) = self.capture.try_send(event) {
            self.lose(&lost);
        }
    }
    /// What a device played or captured and the canceller will not see.
    pub(super) fn lose(&self, event: &Capture) {
        match event {
            Capture::Microphone(listeners, pcm, _) => {
                for listener in listeners {
                    listener.lose(pcm);
                }
            }
            Capture::Reference(streams, pcm, _) => {
                for (echo, _) in streams {
                    echo.lose_reference(pcm);
                }
            }
        }
        self.note_dropped_input();
    }
    pub(super) fn subscribed_listener(&self, recipient: &Recipient) -> Option<Listener> {
        let state = lock(&self.state);
        if state.failed {
            return None;
        }
        let open = !(self.half_duplex && state.playing());
        state
            .peers
            .iter()
            .find(|p| Arc::ptr_eq(&p.active, &recipient.1))
            .and_then(|peer| peer.listener(open))
    }
    pub(super) fn retain_source(
        &self,
        session: &VoiceSession,
        sub: super::shared::Subscription,
    ) -> Result<(), ChannelError> {
        let mut state = lock(&self.state);
        let peer = state
            .peers
            .iter_mut()
            .find(|p| std::ptr::eq(p.session.as_ref(), session))
            .ok_or("capture session already detached")?;
        peer.source = Some(sub);
        Ok(())
    }
    pub(super) async fn replay(&self, peer: &Recipient, bytes: Bytes) {
        peer.replay(bytes, &self.observers).await;
    }
    pub(super) fn note_dropped_input(&self) {
        warn_on_drop(
            &self.dropped_input,
            "microphone receiver is behind the device",
        );
    }
    #[cfg(test)]
    pub(super) fn lost_input(&self) -> u64 {
        self.dropped_input.load(Ordering::Relaxed)
    }
    pub(super) fn render(&self, output: &mut [i16], delay: Option<Duration>) {
        let mut state = lock(&self.state);
        if state.failed {
            output.fill(0);
            return;
        }
        let Some(owner) = state.output_peer() else {
            output.fill(0);
            return;
        };
        let played = owner.speaker.render(output);
        let rendered_samples = owner.speaker.rendered_samples;
        let recipient = owner.recipient();
        let quiet = owner.muted || owner.gated;
        let half_duplex_pause = self.half_duplex && state.playing();
        let paused = quiet || half_duplex_pause;
        let report_physical = !self.observers.physical.is_empty();
        if self.aec.is_none() && self.observers.played.is_empty() && !report_physical {
            return;
        }
        let data = pcm_bytes(output);
        if self.aec.is_some() {
            let streams = state
                .peers
                .iter()
                .filter_map(|peer| peer.echo.clone())
                .map(|echo| {
                    let missing = echo.missing();
                    (echo, missing)
                })
                .collect();
            self.hand_over(Capture::Reference(streams, data.clone(), delay));
        }
        let listeners = if report_physical {
            state
                .peers
                .iter()
                .filter(|peer| !Arc::ptr_eq(&peer.session, &recipient.0))
                .map(|peer| {
                    (
                        peer.recipient(),
                        peer.muted || peer.gated || half_duplex_pause,
                        peer.speaker.rendered_samples,
                    )
                })
                .collect()
        } else {
            Vec::new()
        };
        drop(state);
        if report_physical || !self.observers.played.is_empty() {
            let event = Playback {
                owner: recipient,
                listeners,
                data,
                played,
                rendered_samples,
                paused,
            };
            if let Err(mpsc::error::TrySendError::Full(_)) = self.playback.try_send(event) {
                warn_on_drop(
                    &self.dropped_playback_notifications,
                    "speaker observer is behind the device",
                );
            }
        }
    }
    pub(super) fn microphone(
        &self,
        session: &VoiceSession,
        muted: Option<bool>,
        gated: Option<bool>,
    ) {
        if let Some(peer) = lock(&self.state)
            .peers
            .iter_mut()
            .find(|p| std::ptr::eq(p.session.as_ref(), session))
        {
            if let Some(muted) = muted {
                peer.muted = muted;
            }
            if let Some(gated) = gated {
                peer.gated = gated;
            }
        }
    }
    pub(super) fn append(
        &self,
        session: &VoiceSession,
        bytes: &[u8],
    ) -> Result<usize, ChannelError> {
        self.append_owned(session, bytes, None)
    }
    pub(super) fn append_owned(
        &self,
        session: &VoiceSession,
        bytes: &[u8],
        token: Option<&Arc<()>>,
    ) -> Result<usize, ChannelError> {
        let mut state = lock(&self.state);
        let reserved = state
            .peers
            .iter()
            .filter(|p| !std::ptr::eq(p.session.as_ref(), session))
            .map(|p| p.speaker.buffered())
            .sum();
        let Some(speaker) = Self::speaker(&mut state, session) else {
            return Ok(0);
        };
        match (token, speaker.stream.as_ref()) {
            (None, None) => (),
            (Some(t), Some(owner)) if owner.matches(t) => (),
            _ => return Err("another response owns the local speaker".into()),
        }
        Ok(speaker.append(bytes, reserved))
    }
    fn speaker<'a>(state: &'a mut State, session: &VoiceSession) -> Option<&'a mut Speaker> {
        if state.failed {
            return None;
        }
        state
            .peers
            .iter_mut()
            .find(|p| std::ptr::eq(p.session.as_ref(), session))
            .map(|p| &mut p.speaker)
    }
    pub(super) fn with_speaker<T: Default>(
        &self,
        session: &VoiceSession,
        op: impl FnOnce(&mut Speaker) -> T,
    ) -> T {
        Self::speaker(&mut lock(&self.state), session)
            .map(op)
            .unwrap_or_default()
    }
}
pub(super) fn pcm_bytes(samples: &[i16]) -> Bytes {
    samples.iter().flat_map(|s| s.to_le_bytes()).collect()
}

fn warn_on_drop(counter: &AtomicU64, message: &'static str) {
    let dropped = counter.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    if dropped.is_power_of_two() {
        tracing::warn!(dropped, "{message}");
    }
}

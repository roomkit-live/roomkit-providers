//! Bridge device callbacks to RoomKit without running application code on a device thread.
use super::{
    delivery::{self, Capture, Observers, Playback, Recipient},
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
}
impl Peer {
    fn recipient(&self) -> Recipient {
        (Arc::clone(&self.session), Arc::clone(&self.active))
    }
}

struct State {
    peers: Vec<Peer>,
    speaker: Speaker,
    failed: bool,
}
pub(super) struct Media {
    pub(super) input_rate: u32,
    pub(super) output_rate: u32,
    half_duplex: bool,
    state: Mutex<State>,
    capture: mpsc::Sender<Capture>,
    playback: mpsc::Sender<Playback>,
    dropped_input: AtomicU64,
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
            half_duplex: options.mute_mic_during_playback,
            state: Mutex::new(State {
                peers: Vec::new(),
                speaker: Speaker::new(
                    output_rate,
                    Duration::from_millis(u64::from(options.rt_prebuffer_ms)),
                ),
                failed: false,
            }),
            capture,
            playback,
            dropped_input: AtomicU64::new(0),
            failure,
            observers: Arc::clone(&observers),
        });
        let weak = Arc::downgrade(&media);
        let worker = tokio::spawn(async move {
            let delivery = async {
                tokio::join!(
                    delivery::capture(input, &observers),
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

    pub(super) fn attach(&self, session: Arc<VoiceSession>) -> Result<(), ChannelError> {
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
        state.peers.push(Peer {
            session,
            active: Arc::new(AtomicBool::new(true)),
            muted: false,
            gated: false,
        });
        Ok(())
    }
    pub(super) fn detach(&self, session: &VoiceSession) -> bool {
        let mut state = lock(&self.state);
        if let Some(i) = state
            .peers
            .iter()
            .position(|p| std::ptr::eq(p.session.as_ref(), session))
        {
            let peer = state.peers.remove(i);
            peer.active.store(false, Ordering::Release);
            if i == 0 {
                state.speaker.interrupt();
            }
        }
        state.peers.is_empty()
    }
    pub(super) fn shutdown(&self) {
        let mut state = lock(&self.state);
        for peer in state.peers.drain(..) {
            peer.active.store(false, Ordering::Release);
        }
        state.speaker.interrupt();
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
        for (session, active) in sessions {
            if active.load(Ordering::Acquire) {
                for callback in self.observers.disconnect.snapshot() {
                    callback(Arc::clone(&session));
                }
            }
        }
    }
    pub(super) fn capture(&self, data: Bytes) {
        let state = lock(&self.state);
        if state.failed || (self.half_duplex && state.speaker.playing) {
            return;
        }
        let peers: Vec<_> = state
            .peers
            .iter()
            .filter(|p| !p.muted && !p.gated)
            .map(Peer::recipient)
            .collect();
        drop(state);
        if !peers.is_empty() && self.capture.try_send((peers, data)).is_err() {
            let dropped = self
                .dropped_input
                .fetch_add(1, Ordering::Relaxed)
                .wrapping_add(1);
            if dropped.is_power_of_two() {
                tracing::warn!(dropped, "microphone receiver is behind the device");
            }
        }
    }
    pub(super) fn render(&self, output: &mut [i16]) {
        let mut state = lock(&self.state);
        if state.failed {
            output.fill(0);
            return;
        }
        let played = state.speaker.render(output);
        if let Some(owner) = state.peers.first()
            && !self.observers.played.is_empty()
        {
            let paused = owner.muted || owner.gated || (self.half_duplex && state.speaker.playing);
            let event = Playback {
                owner: owner.recipient(),
                data: pcm_bytes(output),
                played,
                paused,
            };
            drop(state);
            if let Err(mpsc::error::TrySendError::Full(_)) = self.playback.try_send(event) {
                tracing::warn!("speaker observer missed its playback deadline");
                self.fail();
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
    pub(super) fn with_speaker<T: Default>(
        &self,
        session: &VoiceSession,
        op: impl FnOnce(&mut Speaker) -> T,
    ) -> T {
        let mut state = lock(&self.state);
        if !state.failed
            && state
                .peers
                .iter()
                .any(|p| std::ptr::eq(p.session.as_ref(), session))
        {
            op(&mut state.speaker)
        } else {
            T::default()
        }
    }
}
pub(super) fn pcm_bytes(samples: &[i16]) -> Bytes {
    samples.iter().flat_map(|s| s.to_le_bytes()).collect()
}

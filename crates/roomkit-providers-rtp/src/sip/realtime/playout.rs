//! The model supplies arbitrary chunks. Only a response boundary can pad
//! the last packet. The RTP clock runs until that packet has drained.
use super::{AudioPlayedCallback, Subscribers, VoiceSession, lock};
use crate::{Call, Transport};
use bytes::{Bytes, BytesMut};
use roomkit::{ChannelError, voice::AudioFrame};
use std::{
    collections::VecDeque,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{sync::watch, task::JoinHandle, time::Instant};

const PACKET: Duration = Duration::from_millis(20);
const BUFFER_PACKETS: usize = 100;

#[derive(Default, PartialEq)]
enum Boundary {
    #[default]
    None,
    Cut,
    Reporting,
}

#[derive(Default)]
struct Response {
    pcm: BytesMut,
    sealed: bool,
}

#[derive(Default)]
struct Queue {
    responses: VecDeque<Response>,
    generation: u64,
    closed: bool,
    // The last sealed response remains observable even if the model
    // keeps sending silence without another end-of-response marker.
    outcome: Option<bool>,
    boundary: Boundary,
}

struct Pacer {
    transport: Arc<Transport>,
    session: Arc<VoiceSession>,
    callbacks: Arc<Subscribers<AudioPlayedCallback>>,
    queue: Mutex<Queue>,
    changed: watch::Sender<()>,
    rate: u32,
}

pub(super) struct Output {
    pacer: Arc<Pacer>,
    worker: JoinHandle<()>,
}

impl Output {
    pub(super) fn new(
        call: &Call,
        session: &Arc<VoiceSession>,
        callbacks: &Arc<Subscribers<AudioPlayedCallback>>,
    ) -> Result<Self, ChannelError> {
        let (changed, updates) = watch::channel(());
        let pacer = Arc::new(Pacer {
            transport: Arc::clone(&call.transport),
            session: Arc::clone(session),
            callbacks: Arc::clone(callbacks),
            queue: Mutex::default(),
            changed,
            rate: crate::media::pcm_rate(call.transport.payloads().0, 8000),
        });
        let worker = tokio::runtime::Handle::try_current()?.spawn(Arc::clone(&pacer).run(updates));
        Ok(Self { pacer, worker })
    }

    pub(super) fn rate(&self) -> u32 {
        self.pacer.rate
    }

    pub(super) fn active(&self) -> bool {
        !lock(&self.pacer.queue).responses.is_empty()
    }

    pub(super) async fn push(&self, mut data: Bytes) -> Result<(), ChannelError> {
        if !data.len().is_multiple_of(2) {
            return Err("SIP realtime audio requires complete PCM16 samples".into());
        }
        let mut changed = self.pacer.changed.subscribe();
        let generation = lock(&self.pacer.queue).generation;
        while !data.is_empty() {
            let written = {
                let mut queue = lock(&self.pacer.queue);
                if queue.closed || generation != queue.generation {
                    return Ok(());
                }
                queue.append(&mut data, self.pacer.transport.frame_bytes())
            };
            if written {
                self.pacer.changed.send_replace(());
            } else {
                changed.changed().await?;
            }
        }
        Ok(())
    }

    pub(super) fn end(&self) {
        let mut queue = lock(&self.pacer.queue);
        if let Some(response) = queue.responses.back_mut() {
            response.sealed = true;
            queue.outcome = None;
            self.pacer.changed.send_replace(());
        }
    }

    pub(super) async fn wait(&self) -> bool {
        let mut changed = self.pacer.changed.subscribe();
        let generation = lock(&self.pacer.queue).generation;
        loop {
            {
                let queue = lock(&self.pacer.queue);
                if queue.closed || generation != queue.generation {
                    return false;
                }
                if let Some(result) = queue.outcome {
                    return result;
                }
                if queue.responses.is_empty() && queue.boundary == Boundary::None {
                    return true;
                }
            }
            if changed.changed().await.is_err() {
                return false;
            }
        }
    }

    pub(super) fn interrupt(&self) -> bool {
        self.pacer.clear(false)
    }

    pub(super) fn close(&self) {
        self.pacer.clear(true);
        self.worker.abort();
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        self.close();
    }
}

impl Queue {
    // Apply backpressure to the channel after two seconds of audio. Count
    // short, sealed replies as full packets so markers are bounded too.
    fn append(&mut self, data: &mut Bytes, size: usize) -> bool {
        let used: usize = self
            .responses
            .iter()
            .map(|r| {
                if r.sealed {
                    r.pcm.len().max(1).next_multiple_of(size)
                } else {
                    r.pcm.len()
                }
            })
            .sum();
        let available = (BUFFER_PACKETS * size).saturating_sub(used);
        if available == 0 {
            return false;
        }
        if self.responses.back().is_none_or(|r| r.sealed) {
            self.responses.push_back(Response::default());
        }
        let Some(response) = self.responses.back_mut() else {
            return false;
        };
        response
            .pcm
            .extend_from_slice(&data.split_to(data.len().min(available)));
        if self.outcome == Some(false) {
            self.outcome = None;
        }
        true
    }
}

impl Pacer {
    fn clear(&self, close: bool) -> bool {
        let mut queue = lock(&self.queue);
        let active = !queue.responses.is_empty();
        queue.closed |= close;
        queue.responses.clear();
        queue.generation = queue.generation.wrapping_add(1);
        // Only the worker emits events. An observer may interrupt in the
        // middle of the subscriber list for the last transmitted packet.
        if active && !close {
            queue.outcome = Some(false);
            queue.boundary = Boundary::Cut;
        }
        self.changed.send_replace(());
        active
    }

    async fn run(self: Arc<Self>, mut changed: watch::Receiver<()>) {
        let mut deadline = Instant::now();
        loop {
            let packet = match self.next() {
                Ok(Some(packet)) => packet,
                Ok(None) => {
                    if changed.changed().await.is_err() {
                        return;
                    }
                    continue;
                }
                Err(error) => {
                    tracing::warn!(%error, "SIP realtime playback failed");
                    self.clear(false);
                    continue;
                }
            };
            let (pcm, valid) = packet;
            let now = Instant::now();
            if valid == 0 || now.duration_since(deadline) >= PACKET {
                deadline = now;
            }
            self.report(pcm, valid);
            if valid == 0 {
                let mut queue = lock(&self.queue);
                if queue.boundary == Boundary::Reporting {
                    queue.boundary = Boundary::None;
                    if !queue.responses.iter().any(|response| response.sealed) {
                        queue.outcome = Some(true);
                    }
                }
            }
            self.changed.send_replace(());
            if valid > 0 {
                deadline += PACKET;
                tokio::time::sleep_until(deadline).await;
            }
        }
    }

    // Removing a packet and writing it are atomic with respect to interrupt.
    // Observers always run outside the lock and may themselves interrupt.
    fn next(&self) -> Result<Option<(Bytes, usize)>, ChannelError> {
        let size = self.transport.frame_bytes();
        let mut queue = lock(&self.queue);
        if queue.boundary == Boundary::Cut {
            queue.boundary = Boundary::None;
            return Ok(Some((Bytes::new(), 0)));
        }
        let Some(response) = queue.responses.front_mut() else {
            return Ok(None);
        };
        if !response.sealed && response.pcm.len() < size {
            return Ok(None);
        }
        if response.pcm.is_empty() {
            queue.responses.pop_front();
            queue.boundary = Boundary::Reporting;
            return Ok(Some((Bytes::new(), 0)));
        }
        let valid = size.min(response.pcm.len());
        let mut pcm = response.pcm.split_to(valid);
        pcm.resize(size, 0);
        self.transport.audio(&pcm)?;
        Ok(Some((pcm.freeze(), valid)))
    }

    fn report(&self, data: Bytes, valid: usize) {
        let frame = AudioFrame {
            data,
            sample_rate: self.rate,
            channels: 1,
            sample_width: 2,
            timestamp_ms: None,
            metadata: [
                ("played_bytes".into(), valid.into()),
                (
                    "playback_buffer_ms".into(),
                    if valid > 0 { 20 } else { 0 }.into(),
                ),
                ("playback_ended".into(), (valid == 0).into()),
            ]
            .into_iter()
            .collect(),
        };
        for callback in self.callbacks.snapshot() {
            if catch_unwind(AssertUnwindSafe(|| {
                callback(Arc::clone(&self.session), &frame);
            }))
            .is_err()
            {
                tracing::warn!("SIP realtime playback callback panicked");
            }
        }
    }
}

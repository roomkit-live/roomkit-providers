//! A bounded, paced PCM queue shared by block and streaming synthesis.
use super::lock;
use bytes::Bytes;
use futures_util::TryStreamExt;
use roomkit::{
    ChannelError,
    voice::{VoiceAudio, pipeline::PcmRateConverter},
};
use std::{collections::VecDeque, sync::Mutex};
use tokio::sync::{Mutex as AsyncMutex, watch};

pub(super) const RATE: u32 = 48_000;
pub(super) const FRAME: usize = 960;
const CAPACITY: usize = 12 * FRAME * 2;

#[derive(Default)]
struct Queue {
    bytes: VecDeque<u8>,
    generation: u64,
    closed: bool,
}

/// A cancelled or failed TTS stream must leave no buffered speech for its successor.
struct StreamGuard<'a> {
    playback: &'a Playback,
    generation: u64,
    complete: bool,
}
impl Drop for StreamGuard<'_> {
    fn drop(&mut self) {
        if !self.complete {
            let mut q = lock(&self.playback.queue);
            if q.generation == self.generation {
                q.bytes.clear();
                self.playback.space.send_replace(());
            }
        }
    }
}

pub(super) struct Playback {
    queue: Mutex<Queue>,
    space: watch::Sender<()>,
    cut: watch::Sender<u64>,
    writer: AsyncMutex<()>,
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            queue: Mutex::default(),
            space: watch::channel(()).0,
            cut: watch::channel(0).0,
            writer: AsyncMutex::new(()),
        }
    }
}

impl Playback {
    pub(super) fn interrupt(&self, close: bool) {
        let mut queue = lock(&self.queue);
        queue.closed |= close;
        queue.generation = queue.generation.wrapping_add(1);
        queue.bytes.clear();
        self.cut.send_replace(queue.generation);
        self.space.send_replace(());
    }

    pub(super) fn playing(&self) -> bool {
        !lock(&self.queue).bytes.is_empty()
    }

    pub(super) fn end(&self) {
        let mut q = lock(&self.queue);
        let len = q.bytes.len();
        q.bytes.resize(len.next_multiple_of(FRAME * 2), 0);
    }

    pub(super) fn frame(&self) -> [i16; FRAME] {
        let mut pcm = [0; FRAME];
        let mut q = lock(&self.queue);
        if q.bytes.len() >= FRAME * 2 {
            for sample in &mut pcm {
                *sample = i16::from_le_bytes([
                    q.bytes.pop_front().unwrap_or_default(),
                    q.bytes.pop_front().unwrap_or_default(),
                ]);
            }
            self.space.send_replace(());
        }
        pcm
    }

    async fn write(&self, mut bytes: &[u8], generation: u64) -> Result<(), ChannelError> {
        let mut space = self.space.subscribe();
        while !bytes.is_empty() {
            {
                let mut q = lock(&self.queue);
                if q.closed || q.generation != generation {
                    return Ok(());
                }
                let count = CAPACITY.saturating_sub(q.bytes.len()).min(bytes.len());
                let (part, rest) = bytes.split_at(count);
                q.bytes.extend(part);
                bytes = rest;
            }
            if !bytes.is_empty() {
                space.changed().await?;
            }
        }
        Ok(())
    }

    pub(super) async fn send(&self, audio: VoiceAudio<'_>) -> Result<(), ChannelError> {
        let mut cut = self.cut.subscribe();
        let generation = *cut.borrow_and_update();
        tokio::select! {
            biased;
            _ = cut.changed() => Ok(()),
            result = self.produce(audio, generation) => result,
        }
    }

    async fn produce(&self, audio: VoiceAudio<'_>, generation: u64) -> Result<(), ChannelError> {
        let _writer = self.writer.lock().await;
        if lock(&self.queue).closed {
            return Err("WebRTC playback is closed".into());
        }
        match audio {
            VoiceAudio::Bytes(bytes) => self.write(&bytes, generation).await,
            VoiceAudio::Stream(stream) => {
                let mut guard = StreamGuard {
                    playback: self,
                    generation,
                    complete: false,
                };
                self.stream(stream, generation).await?;
                guard.complete = true;
                Ok(())
            }
        }
    }

    async fn stream(
        &self,
        mut stream: futures_util::stream::BoxStream<
            '_,
            Result<roomkit::voice::AudioChunk, ChannelError>,
        >,
        generation: u64,
    ) -> Result<(), ChannelError> {
        let mut converter = None;
        let mut rate = None;
        let mut carry = None;
        while let Some(chunk) = stream.try_next().await? {
            if chunk.channels != 1
                || chunk.format != "pcm_s16le"
                || rate.is_some_and(|r| r != chunk.sample_rate)
            {
                return Err("WebRTC synthesis requires mono PCM16 at a consistent rate".into());
            }
            rate = Some(chunk.sample_rate);
            if converter.is_none() {
                converter = Some(PcmRateConverter::new(chunk.sample_rate, RATE)?);
            }
            if let Some(filter) = &mut converter {
                // A source may split a sample across chunks. Bound individual DSP calls.
                for part in chunk.data.chunks(3840) {
                    let mut data = Vec::with_capacity(part.len() + 1);
                    data.extend(carry.take());
                    data.extend_from_slice(part);
                    if data.len() % 2 != 0 {
                        carry = data.pop();
                    }
                    self.write(&filter.push(Bytes::from(data))?, generation)
                        .await?;
                }
            }
        }
        if carry.is_some() {
            return Err("WebRTC synthesis ended mid-sample".into());
        }
        if let Some(mut filter) = converter {
            self.write(&filter.flush(), generation).await?;
        }
        self.end();
        let mut space = self.space.subscribe();
        while self.playing() {
            space.changed().await?;
        }
        Ok(())
    }
}

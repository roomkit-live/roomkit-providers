//! Optional WebRTC AEC3 for duplex local PCM16 devices.
mod blocks;
mod direct;
#[cfg(test)]
mod tests;
use blocks::Blocks;
use roomkit::voice::{AecProvider, AudioFrame};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}
#[derive(Default, Debug)]
struct Stream {
    bypass: bool,
    blocks: Option<Blocks>,
}
impl Stream {
    fn set_active(&mut self, active: bool) {
        self.bypass = !active;
        if !active && let Some(blocks) = &mut self.blocks {
            blocks.clear_timeline();
        }
    }
}
#[derive(Debug)]
struct Streams {
    bypass: bool,
    closed: bool,
    by_key: HashMap<String, Arc<Mutex<Stream>>>,
}
impl Default for Streams {
    fn default() -> Self {
        Self {
            bypass: true,
            closed: false,
            by_key: HashMap::new(),
        }
    }
}

/// A mono PCM16 echo canceller with independent adaptive state per session.
#[derive(Default, Debug)]
pub struct WebRtcAecProvider {
    delay_ms: Option<u16>,
    speech_recognition: bool,
    streams: Mutex<Streams>,
}
impl WebRtcAecProvider {
    /// Use a fixed device delay in milliseconds, or estimate it from device timestamps.
    #[must_use]
    pub fn new(delay_ms: Option<u16>) -> Self {
        Self {
            delay_ms,
            ..Self::default()
        }
    }
    /// Local speaker and microphone tuning for the speech recognizer.
    #[doc(hidden)]
    pub fn for_speech_recognition(delay_ms: Option<u16>) -> Self {
        Self {
            speech_recognition: true,
            ..Self::new(delay_ms)
        }
    }
    fn apply<T>(
        &self,
        key: &str,
        f: &AudioFrame,
        run: impl FnOnce(&mut Blocks) -> Result<T, sonora::Error>,
    ) -> Option<T> {
        if f.channels != 1
            || f.sample_width != 2
            || !f.data.len().is_multiple_of(2)
            || !(8000..=192_000).contains(&f.sample_rate)
        {
            return None;
        }
        let stream = {
            let mut streams = lock(&self.streams);
            if streams.closed {
                return None;
            }
            if let Some(stream) = streams.by_key.get(key) {
                Arc::clone(stream)
            } else {
                if streams.bypass {
                    return None;
                }
                Arc::clone(streams.by_key.entry(key.to_owned()).or_default())
            }
        };
        let mut stream = lock(&stream);
        if stream.bypass {
            return None;
        }
        if stream
            .blocks
            .as_ref()
            .is_none_or(|b| b.rate != f.sample_rate)
        {
            stream.blocks = Some(Blocks::new(f.sample_rate, self.speech_recognition));
        }
        let result = run(stream.blocks.as_mut()?);
        match result {
            Ok(output) => Some(output),
            Err(error) => {
                tracing::warn!(%error,"resetting the local echo canceller");
                stream.blocks = None;
                None
            }
        }
    }
}
impl AecProvider for WebRtcAecProvider {
    fn name(&self) -> &'static str {
        "webrtc_aec3"
    }
    fn process(&self, mut frame: AudioFrame, stream: &str) -> AudioFrame {
        let delay = self.delay_ms.unwrap_or_else(|| {
            frame
                .metadata
                .get("stream_delay_ms")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0)
                .min(500) as u16
        });
        if let Some(bytes) = self.apply(stream, &frame, |b| b.process(&frame.data, delay)) {
            frame.data = bytes.into();
            frame.metadata.insert("echo_cancelled".into(), true.into());
        }
        frame
    }
    fn feed_reference(&self, frame: &AudioFrame, stream: &str) {
        self.apply(stream, frame, |b| b.feed(&frame.data));
    }
    fn set_active(&self, active: bool) {
        let mut streams = lock(&self.streams);
        if streams.closed {
            return;
        }
        streams.bypass = !active;
        for stream in streams.by_key.values() {
            lock(stream).set_active(active);
        }
    }
    fn supports_stream_activity(&self) -> bool {
        true
    }
    fn set_stream_active(&self, key: &str, active: bool) {
        let mut streams = lock(&self.streams);
        if !streams.closed {
            lock(streams.by_key.entry(key.to_owned()).or_default()).set_active(active);
        }
    }
    fn reset(&self, key: &str) {
        lock(&self.streams).by_key.remove(key);
    }
    fn close(&self) {
        let mut streams = lock(&self.streams);
        streams.closed = true;
        streams.by_key.clear();
    }
}

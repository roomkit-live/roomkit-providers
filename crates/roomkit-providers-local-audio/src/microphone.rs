//! Capture PCM16 at the published source format from CPAL's native samples.
use super::{
    AudioDevice,
    device::{DeviceConfig, Direction, Pcm},
    lock,
};
use bytes::{Bytes, BytesMut};
use cpal::{
    FromSample, SizedSample, Stream, StreamError,
    traits::{DeviceTrait, StreamTrait},
};
use roomkit::{
    ChannelError,
    voice::{
        AudioCaptureSource, AudioFrame, CaptureBuffer, CaptureOptions, pipeline::PcmRateConverter,
    },
};
use std::{
    fmt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

/// An open microphone delivers audio all the time, silence included. One that has
/// delivered nothing for this long is dead, even if the host reported no error.
const STALLED: Duration = Duration::from_secs(3);

/// A local microphone whose device lifetime is independent of its subscribers.
///
/// A device can stop without an error, for instance when another application
/// changes its rate on macOS. Calling `start` again reopens a microphone that
/// failed or went silent, and does nothing to one that works: an application that
/// listens for a long time calls it regularly.
pub struct LocalMicSource {
    buffer: CaptureBuffer,
    input_device: Option<AudioDevice>,
    stream: Mutex<Option<ActiveStream<Stream>>>,
    latency_us: Arc<AtomicU32>,
}
impl fmt::Debug for LocalMicSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalMicSource")
            .field("input_device", &self.input_device)
            .field("buffer", &self.buffer)
            .finish_non_exhaustive()
    }
}
impl LocalMicSource {
    /// Configure the microphone. An omitted selector uses the default input device.
    ///
    /// # Errors
    /// The capture options must describe PCM16 and a valid backlog.
    pub fn new(
        options: CaptureOptions,
        input_device: Option<AudioDevice>,
    ) -> Result<Self, ChannelError> {
        if !(1..=192_000).contains(&options.sample_rate) || !matches!(options.channels, 1 | 2) {
            return Err("unsupported microphone sample rate or channel count".into());
        }
        if options.sample_width != 2 {
            return Err("the local microphone emits PCM16".into());
        }
        Ok(Self {
            buffer: CaptureBuffer::new(options)?,
            input_device,
            stream: Mutex::default(),
            latency_us: Arc::default(),
        })
    }
}
impl LocalMicSource {
    fn open_device(&self, health: &Arc<Health>) -> Result<Stream, ChannelError> {
        let (device, rate) = (self.input_device.as_ref(), self.sample_rate());
        let (block, channels) = (self.block_duration_ms(), self.channels());
        // The converter reads one channel. A stereo source opens at its own rate.
        let mut input = if channels == 1 {
            Direction::Input.configure_shared(device, rate, block, channels)?
        } else {
            Direction::Input.configure(device, rate, block, channels)?
        };
        match self.open_config(&input, health) {
            Err(e)
                if super::hardware::can_retry(&e) && Direction::Input.use_default(&mut input) =>
            {
                self.open_config(&input, health)
            }
            other => other,
        }
    }
    fn open_config(
        &self,
        input: &DeviceConfig,
        health: &Arc<Health>,
    ) -> Result<Stream, ChannelError> {
        if input.config.channels < self.channels() {
            return Err("the input device has too few channels".into());
        }
        if input.config.sample_rate != self.sample_rate() && self.channels() != 1 {
            return Err(format!(
                "microphone does not support {} Hz; select {} Hz for this source",
                self.sample_rate(),
                input.config.sample_rate
            )
            .into());
        }
        let mut converter = PcmRateConverter::new(input.config.sample_rate, self.sample_rate())?;
        let buffer = self.buffer.clone();
        let latency = Arc::clone(&self.latency_us);
        let alive = Arc::clone(health);
        let capture = move |data, timestamp: cpal::InputStreamTimestamp| {
            alive.heard();
            let age = timestamp
                .callback
                .duration_since(&timestamp.capture)
                .and_then(|delay| u32::try_from(delay.as_micros()).ok())
                .filter(|us| *us <= 1_000_000);
            latency.store(age.unwrap_or_default(), Ordering::Relaxed);
            let data = match converter.push(data) {
                // The converter holds back the first samples it needs.
                Ok(data) if data.is_empty() => return,
                Ok(data) => data,
                Err(error) => {
                    tracing::warn!(%error, "discarding malformed microphone audio");
                    return;
                }
            };
            buffer.dispatch(&AudioFrame {
                data,
                sample_rate: buffer.options().sample_rate,
                channels: buffer.options().channels,
                sample_width: 2,
                timestamp_ms: None,
                metadata: age
                    .map(|us| ("capture_latency_us".into(), us.into()))
                    .into_iter()
                    .collect(),
            });
        };
        let health = Arc::clone(health);
        let latency = Arc::clone(&self.latency_us);
        let input = open(input, self.channels(), capture, move |error| {
            stream_error(&error, &health.failed, &latency);
        })?;
        input.play()?;
        Ok(input)
    }
}

fn stream_error(error: &StreamError, failed: &AtomicBool, latency: &AtomicU32) {
    if matches!(error, StreamError::BufferUnderrun) {
        tracing::debug!("shared microphone recovered from an underrun");
    } else {
        latency.store(0, Ordering::Relaxed);
        failed.store(true, Ordering::Release);
        tracing::warn!(%error,"shared microphone stopped; call start to reopen the device");
    }
}

/// What the device callbacks last said of their stream.
struct Health {
    failed: AtomicBool,
    opened: Instant,
    /// Milliseconds from the opening to the last audio.
    last_audio: AtomicU32,
}
impl Health {
    fn new() -> Self {
        Self {
            failed: AtomicBool::new(false),
            opened: Instant::now(),
            last_audio: AtomicU32::new(0),
        }
    }
    fn elapsed(&self) -> u32 {
        // Wraps after 49 days, as does the difference below.
        #[expect(clippy::cast_possible_truncation, reason = "a wrapping clock")]
        let elapsed = self.opened.elapsed().as_millis() as u32;
        elapsed
    }
    fn heard(&self) {
        self.last_audio.store(self.elapsed(), Ordering::Relaxed);
    }
    fn is_good(&self) -> bool {
        if self.failed.load(Ordering::Acquire) {
            return false;
        }
        let last = self.last_audio.load(Ordering::Relaxed);
        let silent = Duration::from_millis(self.elapsed().wrapping_sub(last).into());
        if silent >= STALLED {
            tracing::warn!(
                ?silent,
                "shared microphone went silent; reopening the device"
            );
        }
        silent < STALLED
    }
}

struct ActiveStream<T> {
    _stream: T,
    health: Arc<Health>,
}
fn start_stream<T>(
    slot: &mut Option<ActiveStream<T>>,
    open: impl FnOnce(&Arc<Health>) -> Result<T, ChannelError>,
) -> Result<(), ChannelError> {
    if slot.as_ref().is_some_and(|s| s.health.is_good()) {
        return Ok(());
    }
    slot.take();
    let health = Arc::new(Health::new());
    let stream = open(&health)?;
    // Opening may itself take a while: the silence is counted from its end.
    health.heard();
    *slot = Some(ActiveStream {
        _stream: stream,
        health,
    });
    Ok(())
}
impl AudioCaptureSource for LocalMicSource {
    fn buffer(&self) -> &CaptureBuffer {
        &self.buffer
    }
    fn start(&self) -> Result<(), ChannelError> {
        start_stream(&mut lock(&self.stream), |health| self.open_device(health))
    }
    fn input_latency_ms(&self) -> Option<f64> {
        let micros = self.latency_us.load(Ordering::Relaxed);
        (micros > 0).then(|| f64::from(micros) / 1000.0)
    }
    fn stop(&self) {
        let mut stream = lock(&self.stream);
        drop(stream.take());
        self.latency_us.store(0, Ordering::Relaxed);
    }
}
pub(super) fn open(
    config: &DeviceConfig,
    channels: u16,
    capture: impl FnMut(Bytes, cpal::InputStreamTimestamp) + Send + 'static,
    error: impl FnMut(StreamError) + Send + 'static,
) -> Result<Stream, ChannelError> {
    match config.format {
        Pcm::I16 => build::<i16>(config, channels, capture, error),
        Pcm::I32 => build::<i32>(config, channels, capture, error),
        Pcm::U16 => build::<u16>(config, channels, capture, error),
        Pcm::F32 => build::<f32>(config, channels, capture, error),
        Pcm::F64 => build::<f64>(config, channels, capture, error),
    }
}
fn build<T: SizedSample>(
    device: &DeviceConfig,
    channels: u16,
    mut capture: impl FnMut(Bytes, cpal::InputStreamTimestamp) + Send + 'static,
    error: impl FnMut(StreamError) + Send + 'static,
) -> Result<Stream, ChannelError>
where
    i16: FromSample<T>,
{
    let input = device.config.channels;
    Ok(device.device.build_input_stream(
        &device.config,
        move |data: &[T], info| capture(pcm(data, input, channels), info.timestamp()),
        error,
        None,
    )?)
}
fn pcm<T: SizedSample>(data: &[T], input: u16, channels: u16) -> Bytes
where
    i16: FromSample<T>,
{
    let mut out =
        BytesMut::with_capacity(data.len() / usize::from(input) * usize::from(channels) * 2);
    for frame in data.chunks_exact(usize::from(input)) {
        if channels == 1 {
            let sum: i64 = frame.iter().map(|s| i64::from(s.to_sample::<i16>())).sum();
            let mono = i16::try_from(sum / i64::from(input)).unwrap_or_default();
            out.extend_from_slice(&mono.to_le_bytes());
        } else {
            for sample in frame.iter().take(usize::from(channels)) {
                out.extend_from_slice(&sample.to_sample::<i16>().to_le_bytes());
            }
        }
    }
    out.freeze()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_terminal_error_allows_restart_and_an_open_failure_leaves_the_device_free() {
        let mut slot = None;
        start_stream(&mut slot, |_| Ok(())).unwrap();
        start_stream(&mut slot, |_| Err("healthy stream opened twice".into())).unwrap();
        let failed = &slot.as_ref().unwrap().health.failed;
        let latency = AtomicU32::new(20000);
        stream_error(&StreamError::BufferUnderrun, failed, &latency);
        assert!(!failed.load(Ordering::Acquire));
        assert_eq!(latency.load(Ordering::Relaxed), 20000);
        stream_error(&StreamError::StreamInvalidated, failed, &latency);
        assert_eq!(latency.load(Ordering::Relaxed), 0);
        assert!(start_stream(&mut slot, |_| Err("device unplugged".into())).is_err());
        assert!(slot.is_none());
        start_stream(&mut slot, |_| Ok(())).unwrap();
    }
    #[test]
    fn a_microphone_that_went_silent_without_an_error_is_reopened() {
        let mut slot = None;
        start_stream(&mut slot, |_| Ok(())).unwrap();
        let long_ago = Instant::now().checked_sub(STALLED * 2).unwrap();
        let health = Arc::new(Health {
            opened: long_ago,
            ..Health::new()
        });
        slot.as_mut().unwrap().health = Arc::clone(&health);
        health.heard();
        start_stream(&mut slot, |_| Err("a working stream was reopened".into())).unwrap();
        health.last_audio.store(0, Ordering::Relaxed);
        let mut reopened = false;
        start_stream(&mut slot, |_| {
            reopened = true;
            Ok(())
        })
        .unwrap();
        assert!(reopened);
    }
    #[test]
    fn source_format_selects_raw_stereo_or_downmixed_mono() {
        assert_eq!(
            pcm(&[10_i16, 20, -10, -20], 2, 2).as_ref(),
            [10, 0, 20, 0, 246, 255, 236, 255]
        );
        assert_eq!(
            pcm(&[10_i16, 20, -10, -20], 2, 1).as_ref(),
            [15, 0, 241, 255]
        );
    }
}

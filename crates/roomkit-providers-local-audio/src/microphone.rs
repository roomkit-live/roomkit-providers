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
    voice::{AudioCaptureSource, AudioFrame, CaptureBuffer, CaptureOptions},
};
use std::{
    fmt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
};

/// A local microphone whose device lifetime is independent of its subscribers.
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
    fn open_device(&self, failed: &Arc<AtomicBool>) -> Result<Stream, ChannelError> {
        let mut input = Direction::Input.configure(
            self.input_device.as_ref(),
            self.sample_rate(),
            self.block_duration_ms(),
            self.channels(),
        )?;
        match self.open_config(&input, failed) {
            Err(e)
                if super::hardware::can_retry(&e) && Direction::Input.use_default(&mut input) =>
            {
                self.open_config(&input, failed)
            }
            other => other,
        }
    }
    fn open_config(
        &self,
        input: &DeviceConfig,
        failed: &Arc<AtomicBool>,
    ) -> Result<Stream, ChannelError> {
        if input.config.channels < self.channels() {
            return Err("the input device has too few channels".into());
        }
        if input.config.sample_rate != self.sample_rate() {
            return Err(format!(
                "microphone does not support {} Hz; select {} Hz for this source",
                self.sample_rate(),
                input.config.sample_rate
            )
            .into());
        }
        let buffer = self.buffer.clone();
        let latency = Arc::clone(&self.latency_us);
        let capture = move |data, timestamp: cpal::InputStreamTimestamp| {
            let age = timestamp
                .callback
                .duration_since(&timestamp.capture)
                .and_then(|delay| u32::try_from(delay.as_micros()).ok())
                .filter(|us| *us <= 1_000_000);
            latency.store(age.unwrap_or_default(), Ordering::Relaxed);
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
        let failed = Arc::clone(failed);
        let latency = Arc::clone(&self.latency_us);
        let input = open(input, self.channels(), capture, move |error| {
            stream_error(&error, &failed, &latency);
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

struct ActiveStream<T> {
    _stream: T,
    failed: Arc<AtomicBool>,
}
fn start_stream<T>(
    slot: &mut Option<ActiveStream<T>>,
    open: impl FnOnce(&Arc<AtomicBool>) -> Result<T, ChannelError>,
) -> Result<(), ChannelError> {
    if slot
        .as_ref()
        .is_some_and(|s| !s.failed.load(Ordering::Acquire))
    {
        return Ok(());
    }
    slot.take();
    let failed = Arc::new(AtomicBool::new(false));
    let stream = open(&failed)?;
    *slot = Some(ActiveStream {
        _stream: stream,
        failed,
    });
    Ok(())
}
impl AudioCaptureSource for LocalMicSource {
    fn buffer(&self) -> &CaptureBuffer {
        &self.buffer
    }
    fn start(&self) -> Result<(), ChannelError> {
        start_stream(&mut lock(&self.stream), |failed| self.open_device(failed))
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
        let failed = &slot.as_ref().unwrap().failed;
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

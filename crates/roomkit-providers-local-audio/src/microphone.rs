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
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

/// An open microphone delivers audio all the time, silence included. One that has
/// delivered nothing for this long is dead, even if the host reported no error.
const STALLED: Duration = Duration::from_secs(3);
/// How often a started microphone is checked.
const CHECK: Duration = Duration::from_secs(1);

/// A local microphone whose device lifetime is independent of its subscribers.
///
/// It stays open from `start` to `stop`. A device that fails, is unplugged or goes
/// silent without an error, for instance when another application changes its rate
/// on macOS, is reopened as soon as it can be.
pub struct LocalMicSource {
    device: Arc<Microphone>,
    open: KeptOpen<Stream>,
}

/// How to open the device, and where its audio goes.
struct Microphone {
    buffer: CaptureBuffer,
    input_device: Option<AudioDevice>,
    latency_us: Arc<AtomicU32>,
}
impl fmt::Debug for LocalMicSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalMicSource")
            .field("input_device", &self.device.input_device)
            .field("buffer", &self.device.buffer)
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
        let device = Arc::new(Microphone {
            buffer: CaptureBuffer::new(options)?,
            input_device,
            latency_us: Arc::default(),
        });
        let opened = Arc::clone(&device);
        Ok(Self {
            device,
            open: KeptOpen::new(CHECK, move |health| opened.open_device(health)),
        })
    }
}
impl Microphone {
    fn open_device(&self, health: &Arc<Health>) -> Result<Stream, ChannelError> {
        let options = self.buffer.options();
        let (device, rate) = (self.input_device.as_ref(), options.sample_rate);
        let (block, channels) = (options.block_duration_ms, options.channels);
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
        let (rate, channels) = {
            let options = self.buffer.options();
            (options.sample_rate, options.channels)
        };
        if input.config.channels < channels {
            return Err("the input device has too few channels".into());
        }
        if input.config.sample_rate != rate && channels != 1 {
            return Err(format!(
                "microphone does not support {rate} Hz; select {} Hz for this source",
                input.config.sample_rate
            )
            .into());
        }
        let mut converter = PcmRateConverter::new(input.config.sample_rate, rate)?;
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
        let input = open(input, channels, capture, move |error| {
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
        tracing::warn!(%error, "shared microphone stopped; reopening the device");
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

type Open<T> = dyn Fn(&Arc<Health>) -> Result<T, ChannelError> + Send + Sync;

/// A stream kept open from `start` to `stop` by a thread that checks it.
struct KeptOpen<T> {
    slot: Arc<Mutex<Slot<T>>>,
    open: Arc<Open<T>>,
    check: Duration,
}
struct Slot<T> {
    stream: Option<ActiveStream<T>>,
    /// Present between `start` and `stop`. Dropping it ends the thread.
    watch: Option<mpsc::Sender<()>>,
}
impl<T: Send + 'static> KeptOpen<T> {
    fn new(
        check: Duration,
        open: impl Fn(&Arc<Health>) -> Result<T, ChannelError> + Send + Sync + 'static,
    ) -> Self {
        Self {
            slot: Arc::new(Mutex::new(Slot {
                stream: None,
                watch: None,
            })),
            open: Arc::new(open),
            check,
        }
    }

    /// Open the stream, unless it is open and works. A first failure leaves it stopped.
    fn start(&self) -> Result<(), ChannelError> {
        let mut slot = lock(&self.slot);
        start_stream(&mut slot.stream, |health| (self.open)(health))?;
        if slot.watch.is_none() {
            let (watch, stopped) = mpsc::channel();
            let (weak, open, check) = (
                Arc::downgrade(&self.slot),
                Arc::clone(&self.open),
                self.check,
            );
            let spawned = thread::Builder::new()
                .name("roomkit-microphone".into())
                .spawn(move || keep_open(&weak, &open, &stopped, check));
            if let Err(error) = spawned {
                slot.stream = None;
                return Err(error.into());
            }
            slot.watch = Some(watch);
        }
        Ok(())
    }

    fn stop(&self) {
        let mut slot = lock(&self.slot);
        slot.watch = None;
        slot.stream = None;
    }
}
impl<T> Drop for KeptOpen<T> {
    fn drop(&mut self) {
        // The thread may hold the slot: the device is released here all the same.
        let mut slot = lock(&self.slot);
        slot.watch = None;
        slot.stream = None;
    }
}

fn keep_open<T>(
    slot: &Weak<Mutex<Slot<T>>>,
    open: &Arc<Open<T>>,
    stopped: &mpsc::Receiver<()>,
    check: Duration,
) {
    let mut available = true;
    while stopped.recv_timeout(check) == Err(mpsc::RecvTimeoutError::Timeout) {
        let Some(slot) = slot.upgrade() else { return };
        let mut slot = lock(&slot);
        // Stopped since the wait ended: the device is no longer ours to open.
        if stopped.try_recv() == Err(mpsc::TryRecvError::Disconnected) {
            return;
        }
        let reopened = start_stream(&mut slot.stream, |health| open(health));
        match &reopened {
            Err(error) if available => {
                tracing::warn!(%error, "the shared microphone is unavailable; trying again");
            }
            Ok(()) if !available => tracing::info!("the shared microphone is back"),
            _ => {}
        }
        available = reopened.is_ok();
    }
}

impl AudioCaptureSource for LocalMicSource {
    fn buffer(&self) -> &CaptureBuffer {
        &self.device.buffer
    }
    fn start(&self) -> Result<(), ChannelError> {
        self.open.start()
    }
    fn input_latency_ms(&self) -> Option<f64> {
        let micros = self.device.latency_us.load(Ordering::Relaxed);
        (micros > 0).then(|| f64::from(micros) / 1000.0)
    }
    fn stop(&self) {
        self.open.stop();
        self.device.latency_us.store(0, Ordering::Relaxed);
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
    /// A device the test breaks, that says what is done to it.
    struct Fake {
        events: mpsc::Receiver<&'static str>,
        health: Arc<Mutex<Option<Arc<Health>>>>,
        present: Arc<AtomicBool>,
        kept: KeptOpen<Opened>,
    }
    struct Opened(mpsc::Sender<&'static str>);
    impl Drop for Opened {
        fn drop(&mut self) {
            let _ = self.0.send("released");
        }
    }
    fn fake() -> Fake {
        let (tx, events) = mpsc::channel();
        let health = Arc::new(Mutex::new(None));
        let present = Arc::new(AtomicBool::new(true));
        let (seen, there) = (Arc::clone(&health), Arc::clone(&present));
        let kept = KeptOpen::new(Duration::from_millis(1), move |health: &Arc<Health>| {
            if !there.load(Ordering::Acquire) {
                let _ = tx.send("absent");
                return Err("no such device".into());
            }
            *lock(&seen) = Some(Arc::clone(health));
            let _ = tx.send("opened");
            Ok(Opened(tx.clone()))
        });
        Fake {
            events,
            health,
            present,
            kept,
        }
    }
    impl Fake {
        fn next(&self) -> &'static str {
            self.events.recv_timeout(Duration::from_secs(5)).unwrap()
        }
        fn fail(&self) {
            let health = lock(&self.health);
            health
                .as_ref()
                .unwrap()
                .failed
                .store(true, Ordering::Release);
        }
    }

    #[test]
    fn a_started_microphone_comes_back_by_itself_until_it_is_stopped() {
        let fake = fake();
        fake.kept.start().unwrap();
        assert_eq!(fake.next(), "opened");
        fake.present.store(false, Ordering::Release);
        fake.fail();
        assert_eq!(
            [fake.next(), fake.next(), fake.next()],
            ["released", "absent", "absent"]
        );
        fake.present.store(true, Ordering::Release);
        while fake.next() != "opened" {}
        fake.kept.stop();
        assert_eq!(fake.next(), "released");
        fake.fail();
        assert!(fake.events.recv_timeout(Duration::from_millis(50)).is_err());
    }
    #[test]
    fn a_microphone_that_never_opened_is_not_retried() {
        let fake = fake();
        fake.present.store(false, Ordering::Release);
        assert!(fake.kept.start().is_err());
        assert_eq!(fake.next(), "absent");
        assert!(fake.events.recv_timeout(Duration::from_millis(50)).is_err());
    }
    #[test]
    fn dropping_the_source_releases_the_device() {
        let Fake { events, kept, .. } = fake();
        kept.start().unwrap();
        drop(kept);
        assert_eq!(events.iter().collect::<Vec<_>>(), ["opened", "released"]);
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

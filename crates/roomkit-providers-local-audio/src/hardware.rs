//! Keep device streams alive together and release both if either cannot start.
use super::microphone;
use super::{
    LocalAudioOptions,
    delivery::Observers,
    device::{DeviceConfig, Direction, Pcm},
    media::Media,
};
use cpal::{
    FromSample, SizedSample, Stream,
    traits::{DeviceTrait, StreamTrait},
};
use roomkit::ChannelError;
use std::sync::Arc;
use tokio::task::JoinHandle;

pub(super) struct Running {
    pub(super) media: Arc<Media>,
    pub(super) streams: Vec<Stream>,
    pub(super) worker: JoinHandle<()>,
}
impl Drop for Running {
    fn drop(&mut self) {
        self.media.shutdown();
        self.worker.abort();
    }
}

pub(super) fn open(
    options: &LocalAudioOptions,
    observers: Arc<Observers>,
) -> Result<Running, ChannelError> {
    let input = Direction::Input.configure_shared(
        options.input_device.as_ref(),
        options.input_sample_rate,
        options.block_duration_ms,
        1,
    )?;
    let output = Direction::Output.configure(
        options.output_device.as_ref(),
        options.output_sample_rate,
        options.block_duration_ms,
        1,
    )?;
    with_fallback(
        input,
        output,
        move |i, o| open_pair(i, o, options, Arc::clone(&observers)),
        Direction::use_default,
    )
}
// Some hosts describe discrete hardware rates by their minimum and maximum.
// Only a successful open establishes the actual configuration of a direction.
fn with_fallback<T, R>(
    mut input: T,
    mut output: T,
    mut attempt: impl FnMut(&T, &T) -> Result<R, (Direction, ChannelError)>,
    fallback: impl Fn(Direction, &mut T) -> bool,
) -> Result<R, ChannelError> {
    let (mut input_retried, mut output_retried) = (false, false);
    loop {
        match attempt(&input, &output) {
            Ok(result) => return Ok(result),
            Err((direction, error)) => {
                let (selected, retried) = match direction {
                    Direction::Input => (&mut input, &mut input_retried),
                    Direction::Output => (&mut output, &mut output_retried),
                };
                if std::mem::replace(retried, true)
                    || !can_retry(&error)
                    || !fallback(direction, selected)
                {
                    return Err(error);
                }
            }
        }
    }
}
fn open_pair(
    input: &DeviceConfig,
    output: &DeviceConfig,
    options: &LocalAudioOptions,
    observers: Arc<Observers>,
) -> Result<Running, (Direction, ChannelError)> {
    let (media, worker) = Media::new(
        input.config.sample_rate,
        output.config.sample_rate,
        options,
        observers,
    );
    let mut running = Running {
        media,
        worker,
        streams: Vec::new(),
    };
    let capture = Arc::clone(&running.media);
    let input = microphone::open(
        input,
        1,
        move |bytes, time| capture.capture(bytes, time.callback.duration_since(&time.capture)),
        on_error(&running.media),
    )
    .map_err(|e| (Direction::Input, e))?;
    let output = output_stream(output, &running.media).map_err(|e| (Direction::Output, e))?;
    output.play().map_err(|e| (Direction::Output, e.into()))?;
    input.play().map_err(|e| (Direction::Input, e.into()))?;
    running.streams.extend([input, output]);
    Ok(running)
}

fn on_error(media: &Arc<Media>) -> impl FnMut(cpal::StreamError) + Send + 'static {
    let media = Arc::clone(media);
    move |error| {
        if matches!(error, cpal::StreamError::BufferUnderrun) {
            tracing::debug!("local audio device recovered from an underrun");
        } else {
            tracing::warn!(%error,"local audio device stream failed");
            media.fail();
        }
    }
}
fn output_stream(device: &DeviceConfig, media: &Arc<Media>) -> Result<Stream, ChannelError> {
    match device.format {
        Pcm::I16 => speaker::<i16>(device, media),
        Pcm::F32 => speaker::<f32>(device, media),
        Pcm::U16 => speaker::<u16>(device, media),
        Pcm::I32 => speaker::<i32>(device, media),
        Pcm::F64 => speaker::<f64>(device, media),
    }
}

/// With a shared source only the speaker belongs to the transport.
#[expect(
    clippy::needless_pass_by_value,
    reason = "both device openers implement the same owned worker factory signature"
)]
pub(super) fn open_output(
    options: &LocalAudioOptions,
    observers: Arc<Observers>,
) -> Result<Running, ChannelError> {
    let mut device = Direction::Output.configure(
        options.output_device.as_ref(),
        options.output_sample_rate,
        options.block_duration_ms,
        1,
    )?;
    let attempt = |device: &DeviceConfig| -> Result<Running, ChannelError> {
        let (media, worker) = Media::new(
            options.input_sample_rate,
            device.config.sample_rate,
            options,
            Arc::clone(&observers),
        );
        let mut running = Running {
            media,
            worker,
            streams: Vec::new(),
        };
        let stream = output_stream(device, &running.media)?;
        stream.play()?;
        running.streams.push(stream);
        Ok(running)
    };
    match attempt(&device) {
        Err(e) if can_retry(&e) && Direction::Output.use_default(&mut device) => attempt(&device),
        result => result,
    }
}
pub(super) fn can_retry(error: &ChannelError) -> bool {
    matches!(
        error.downcast_ref::<cpal::BuildStreamError>(),
        Some(
            cpal::BuildStreamError::StreamConfigNotSupported
                | cpal::BuildStreamError::InvalidArgument
        )
    )
}
fn speaker<T: SizedSample + FromSample<i16>>(
    device: &DeviceConfig,
    media: &Arc<Media>,
) -> Result<Stream, ChannelError> {
    let channels = usize::from(device.config.channels);
    let playback = Arc::clone(media);
    let mut mono = Vec::<i16>::new();
    Ok(device.device.build_output_stream(
        &device.config,
        move |data: &mut [T], info| {
            mono.resize(data.len() / channels, 0);
            let time = info.timestamp();
            playback.render(&mut mono, time.playback.duration_since(&time.callback));
            for (frame, sample) in data.chunks_exact_mut(channels).zip(mono.iter()) {
                frame.fill(T::from_sample(*sample));
            }
        },
        on_error(media),
        None,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_refused_rate_retries_only_the_microphone_and_returns_its_open_rate() {
        let mut attempts = Vec::new();
        let rates = with_fallback(
            24_000,
            24_000,
            |input, output| {
                attempts.push((*input, *output));
                if *input == 24_000 {
                    Err((
                        Direction::Input,
                        cpal::BuildStreamError::StreamConfigNotSupported.into(),
                    ))
                } else {
                    Ok((*input, *output))
                }
            },
            |_, config| {
                *config = 48_000;
                true
            },
        )
        .unwrap();
        assert_eq!(rates, (48_000, 24_000));
        assert_eq!(attempts, [(24_000, 24_000), (48_000, 24_000)]);
    }
}

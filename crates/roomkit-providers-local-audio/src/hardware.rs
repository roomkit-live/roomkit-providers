//! Keep device streams alive together and release both if either cannot start.
use super::{
    LocalAudioOptions,
    delivery::Observers,
    device::{DeviceConfig, Direction, Pcm},
    media::Media,
};
use bytes::BytesMut;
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
    let input = Direction::Input.configure(
        options.input_device.as_ref(),
        options.input_sample_rate,
        options.block_duration_ms,
    )?;
    let output = Direction::Output.configure(
        options.output_device.as_ref(),
        options.output_sample_rate,
        options.block_duration_ms,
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
                    || !matches!(
                        error.downcast_ref::<cpal::BuildStreamError>(),
                        Some(
                            cpal::BuildStreamError::StreamConfigNotSupported
                                | cpal::BuildStreamError::InvalidArgument
                        )
                    )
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
    let input = match input.format {
        Pcm::I16 => microphone::<i16>(input, &running.media),
        Pcm::F32 => microphone::<f32>(input, &running.media),
        Pcm::U16 => microphone::<u16>(input, &running.media),
        Pcm::I32 => microphone::<i32>(input, &running.media),
        Pcm::F64 => microphone::<f64>(input, &running.media),
    }
    .map_err(|e| (Direction::Input, e))?;
    let output = match output.format {
        Pcm::I16 => speaker::<i16>(output, &running.media),
        Pcm::F32 => speaker::<f32>(output, &running.media),
        Pcm::U16 => speaker::<u16>(output, &running.media),
        Pcm::I32 => speaker::<i32>(output, &running.media),
        Pcm::F64 => speaker::<f64>(output, &running.media),
    }
    .map_err(|e| (Direction::Output, e))?;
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
fn microphone<T: SizedSample>(
    device: &DeviceConfig,
    media: &Arc<Media>,
) -> Result<Stream, ChannelError>
where
    i16: FromSample<T>,
{
    let channels = usize::from(device.config.channels);
    let count = i64::from(device.config.channels);
    let capture = Arc::clone(media);
    Ok(device.device.build_input_stream(
        &device.config,
        move |data: &[T], _| {
            let mut bytes = BytesMut::with_capacity(data.len() / channels * 2);
            for frame in data.chunks_exact(channels) {
                let sum: i64 = frame.iter().map(|s| i64::from(s.to_sample::<i16>())).sum();
                let mono = i16::try_from(sum / count).unwrap_or_default();
                bytes.extend_from_slice(&mono.to_le_bytes());
            }
            capture.capture(bytes.freeze());
        },
        on_error(media),
        None,
    )?)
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
        move |data: &mut [T], _| {
            mono.resize(data.len() / channels, 0);
            playback.render(&mut mono);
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

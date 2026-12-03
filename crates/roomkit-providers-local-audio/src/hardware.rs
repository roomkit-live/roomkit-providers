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
        Pcm::I16 => microphone::<i16>(&input, &running.media)?,
        Pcm::F32 => microphone::<f32>(&input, &running.media)?,
        Pcm::U16 => microphone::<u16>(&input, &running.media)?,
    };
    let output = match output.format {
        Pcm::I16 => speaker::<i16>(&output, &running.media)?,
        Pcm::F32 => speaker::<f32>(&output, &running.media)?,
        Pcm::U16 => speaker::<u16>(&output, &running.media)?,
    };
    output.play()?;
    input.play()?;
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

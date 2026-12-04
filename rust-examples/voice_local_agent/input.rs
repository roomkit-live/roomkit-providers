//! A live microphone or a single prerecorded turn, both exposed as timed PCM chunks.
use futures_util::{
    StreamExt,
    stream::{self, BoxStream},
};
use roomkit::{
    ChannelError,
    voice::{
        AudioCaptureSource, AudioChunk, CaptureOptions, CaptureSubscribeOptions,
        CaptureSubscription,
    },
};
use roomkit_providers_local_audio::LocalMicSource;
use std::{
    ffi::OsStr,
    fs::File,
    io::Read,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::mpsc;

pub(super) type Audio = BoxStream<'static, Result<AudioChunk, ChannelError>>;

pub(super) enum Input {
    Microphone(Arc<LocalMicSource>),
    Recording(Option<PathBuf>),
}

impl Input {
    pub(super) fn from_args() -> Result<Self, ChannelError> {
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        match args.as_slice() {
            [] => {
                let rate = std::env::var("AUDIO_INPUT_RATE").map_or(Ok(16_000), |r| r.parse())?;
                let mic = LocalMicSource::new(
                    CaptureOptions {
                        sample_rate: rate,
                        backlog_seconds: 0.1,
                        ..Default::default()
                    },
                    None,
                )?;
                Ok(Self::Microphone(Arc::new(mic)))
            }
            [flag, path] if flag == OsStr::new("--pcm") => Ok(Self::Recording(Some(path.into()))),
            _ => Err("usage: voice_local_agent [--pcm 16khz-mono-s16le.pcm]".into()),
        }
    }

    pub(super) fn next_turn(&mut self) -> Result<Option<Audio>, ChannelError> {
        match self {
            Self::Microphone(mic) => microphone(Arc::clone(mic)).map(Some),
            Self::Recording(path) => path.take().map(recording).transpose(),
        }
    }
}

struct Listening {
    mic: Arc<dyn AudioCaptureSource>,
    subscription: CaptureSubscription,
}
impl Drop for Listening {
    fn drop(&mut self) {
        self.mic.stop();
        self.subscription.unsubscribe();
    }
}

fn microphone(mic: Arc<impl AudioCaptureSource + 'static>) -> Result<Audio, ChannelError> {
    let (send, recv) = mpsc::channel(128);
    let overflow = Arc::new(AtomicBool::new(false));
    let lost = Arc::clone(&overflow);
    let subscription = mic.subscribe(
        Arc::new(move |frame| {
            let mut chunk = AudioChunk::new(frame.data.clone());
            chunk.sample_rate = frame.sample_rate;
            if send.try_send(chunk).is_err() {
                lost.store(true, Ordering::Release);
            }
        }),
        CaptureSubscribeOptions::default(),
    )?;
    let listening = Listening { mic, subscription };
    listening.mic.start()?;
    let state = (recv, listening);
    Ok(stream::try_unfold(state, move |(mut recv, listening)| {
        let overflow = Arc::clone(&overflow);
        async move {
            let chunk = recv.recv().await;
            if overflow.load(Ordering::Acquire) {
                return Err("microphone capture could not keep up".into());
            }
            Ok(chunk.map(|chunk| (chunk, (recv, listening))))
        }
    })
    .boxed())
}

fn recording(path: PathBuf) -> Result<Audio, ChannelError> {
    const BLOCK_BYTES: usize = 640; // 20 ms of 16 kHz mono PCM16.
    const LIMIT: usize = 60 * 16_000 * 2;
    let mut bytes = Vec::new();
    File::open(path)?
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.is_empty() || bytes.len() > LIMIT || !bytes.len().is_multiple_of(2) {
        return Err("expected up to 60 seconds of nonempty mono PCM16 at 16 kHz".into());
    }
    // A recording ends abruptly. Feed a second of quiet as the microphone would.
    bytes.resize(bytes.len() + 16_000 * 2, 0);
    let chunks: Vec<_> = bytes
        .chunks(BLOCK_BYTES)
        .map(|block| AudioChunk::new(block.to_vec().into()))
        .collect();
    Ok(stream::iter(chunks)
        .then(|chunk| async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            Ok(chunk)
        })
        .boxed())
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::TryStreamExt;
    use roomkit::voice::{FeedBlocksOptions, MockCaptureSource};

    #[tokio::test]
    async fn streaming_uses_the_capture_rate_and_stops_the_mic_when_dropped()
    -> Result<(), ChannelError> {
        let mic = Arc::new(MockCaptureSource::new(CaptureOptions {
            sample_rate: 48_000,
            ..Default::default()
        })?);
        let mut stream = microphone(Arc::clone(&mic))?;
        assert!(mic.started());
        let blocks = mic.feed_blocks(1, FeedBlocksOptions { fill: 42 })?;
        let chunk = stream.try_next().await?.ok_or("missing frame")?;
        assert_eq!(chunk.sample_rate, 48_000);
        assert_eq!(chunk.data, blocks.concat());
        drop(stream);
        assert!(!mic.started());
        Ok(())
    }
}

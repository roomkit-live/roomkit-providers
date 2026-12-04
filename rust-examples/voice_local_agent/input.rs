//! Capture one bounded microphone turn, or read one recorded turn for a device-free check.
use roomkit::{
    ChannelError,
    voice::{AudioCaptureSource, AudioChunk, CaptureOptions, CaptureSubscribeOptions},
};
use roomkit_providers_local_audio::LocalMicSource;
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read},
    path::PathBuf,
    sync::{Arc, Mutex},
};

const TURN_SECONDS: u32 = 60;
const MAX_BYTES: usize = TURN_SECONDS as usize * 16_000 * 2;

pub(super) enum Input {
    Microphone(LocalMicSource),
    Recording(Option<PathBuf>),
}

impl Input {
    pub(super) fn from_args() -> Result<Self, ChannelError> {
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        match args.as_slice() {
            [] => Ok(Self::Microphone(LocalMicSource::new(
                CaptureOptions {
                    backlog_seconds: f64::from(TURN_SECONDS),
                    max_backlog_bytes: Some(MAX_BYTES),
                    ..Default::default()
                },
                None,
            )?)),
            [flag, path] if flag == OsStr::new("--pcm") => Ok(Self::Recording(Some(path.into()))),
            _ => Err("usage: voice_local_agent [--pcm 16khz-mono-s16le.pcm]".into()),
        }
    }

    pub(super) fn next_turn(&mut self) -> Result<Option<AudioChunk>, ChannelError> {
        match self {
            Self::Microphone(mic) => record(mic),
            Self::Recording(path) => path.take().map(read_recording).transpose(),
        }
    }
}

fn read_recording(path: PathBuf) -> Result<AudioChunk, ChannelError> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.is_empty() || bytes.len() > MAX_BYTES || !bytes.len().is_multiple_of(2) {
        return Err("expected up to 60 seconds of nonempty mono PCM16 at 16 kHz".into());
    }
    Ok(AudioChunk::new(bytes.into()))
}

fn record(mic: &LocalMicSource) -> Result<Option<AudioChunk>, ChannelError> {
    use std::io::Write;
    loop {
        let start = mic.mark();
        mic.start()?;
        let line = writeln!(
            io::stderr(),
            "Listening. Speak, then press Enter to send (Ctrl+D to quit)."
        )
        .and_then(|()| io::stdin().read_line(&mut String::new()));
        mic.stop();
        if line? == 0 {
            return Ok(None);
        }
        match captured(mic, start)? {
            Some(chunk) if !chunk.data.is_empty() => return Ok(Some(chunk)),
            None => writeln!(
                io::stderr(),
                "The turn exceeded 60 seconds. Please say it again."
            )?,
            Some(_) => {}
        }
    }
}

fn captured(
    mic: &impl AudioCaptureSource,
    start: roomkit::voice::CaptureMark,
) -> Result<Option<AudioChunk>, ChannelError> {
    let bytes = Arc::new(Mutex::new(Vec::new()));
    let audio = Arc::clone(&bytes);
    let subscription = mic.subscribe(
        Arc::new(move |frame| {
            audio
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .extend_from_slice(&frame.data);
        }),
        CaptureSubscribeOptions {
            since: Some(start),
            ..Default::default()
        },
    )?;
    subscription.unsubscribe();
    if subscription.truncated {
        return Ok(None);
    }
    let bytes = std::mem::take(
        &mut *bytes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    );
    Ok(Some(AudioChunk::new(bytes.into())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use roomkit::voice::{FeedBlocksOptions, MockCaptureSource};

    #[test]
    fn each_turn_starts_at_its_mark_and_a_truncated_turn_is_declined() -> Result<(), ChannelError> {
        let mic = MockCaptureSource::new(CaptureOptions {
            max_backlog_bytes: Some(640),
            ..Default::default()
        })?;
        mic.start()?;
        let first = mic.mark();
        mic.feed_blocks(1, FeedBlocksOptions::default())?;
        let second = mic.mark();
        let blocks = mic.feed_blocks(1, FeedBlocksOptions { fill: 42 })?;
        mic.stop();
        assert!(captured(&mic, first)?.is_none());
        assert_eq!(
            captured(&mic, second)?.ok_or("missing turn")?.data,
            blocks.concat()
        );
        Ok(())
    }
}

//! Optional prerecorded PCM input for the same continuous recognition path.
use futures_util::{
    StreamExt,
    stream::{self, BoxStream},
};
use roomkit::{ChannelError, voice::AudioChunk};
use std::{ffi::OsStr, fs::File, io::Read, path::PathBuf, time::Duration};
pub(super) type Audio = BoxStream<'static, Result<AudioChunk, ChannelError>>;

pub(super) enum Input {
    Microphone,
    Text,
    Recording(Audio),
    SpeakingDemo,
}

pub(super) fn from_args() -> Result<Input, ChannelError> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [] => Ok(Input::Microphone),
        [flag] if flag == OsStr::new("--text") => Ok(Input::Text),
        [flag] if flag == OsStr::new("--demo-speaking") => Ok(Input::SpeakingDemo),
        [flag, path] if flag == OsStr::new("--pcm") => recording(path.into()).map(Input::Recording),
        _ => Err(
            "usage: voice_local_agent [--text | --demo-speaking | --pcm 16khz-mono-s16le.pcm]"
                .into(),
        ),
    }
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

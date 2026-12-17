#![doc = include_str!("../README.md")]
mod decoder;
mod encoder;
mod pixels;
mod recorder;
mod resizer;

pub use decoder::FfmpegVideoDecoder;
pub use encoder::{FfmpegVideoEncoder, FfmpegVideoEncoderOptions};
pub use recorder::{FfmpegMediaRecorder, FfmpegVideoRecorder};
pub use resizer::FfmpegVideoResizer;

use ffmpeg_next as av;
use roomkit::ChannelError;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

fn init() -> Result<(), ChannelError> {
    static INIT: OnceLock<Result<(), av::Error>> = OnceLock::new();
    (*INIT.get_or_init(av::init))?;
    Ok(())
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

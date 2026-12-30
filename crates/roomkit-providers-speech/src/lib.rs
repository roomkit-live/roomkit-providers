//! Phrase and audio stream adapters shared by standalone speech providers.
mod hub;
mod mono;
mod phrases;
mod wav;
use futures_util::{
    StreamExt, TryStreamExt,
    stream::{self, BoxStream},
};
pub use hub::hub_snapshot;
pub use mono::linear_mono_pcm16;
pub use phrases::{has_speech, phrases};
use roomkit::{ChannelError, voice::AudioChunk};
pub use wav::{collect_wav, collect_wav_bounded, pcm_wav, pcm16_wav};

/// Fallible stream of audio frames.
pub type Audio<'a> = BoxStream<'a, Result<AudioChunk, ChannelError>>;

/// Append one end marker carrying the last sample rate on successful completion.
pub fn finish_audio(audio: Audio<'_>, rate: u32) -> Audio<'_> {
    stream::try_unfold((audio, Some(rate)), |(mut audio, last_rate)| async move {
        let Some(rate) = last_rate else {
            return Ok(None);
        };
        if let Some(chunk) = audio.try_next().await? {
            let rate = chunk.sample_rate;
            Ok(Some((chunk, (audio, Some(rate)))))
        } else {
            let end = AudioChunk {
                sample_rate: rate,
                is_final: true,
                ..AudioChunk::new(Vec::new().into())
            };
            Ok(Some((end, (audio, None))))
        }
    })
    .boxed()
}

#[cfg(feature = "wake")]
pub mod wake;

#[cfg(feature = "remote")]
pub mod remote;

#[cfg(feature = "remote")]
pub mod synthesis;

#[cfg(feature = "remote")]
pub mod duplex;

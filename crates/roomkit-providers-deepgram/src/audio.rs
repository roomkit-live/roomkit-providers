//! Validate the decoded audio that the Deepgram request describes as linear16.
use roomkit::{
    ChannelError,
    voice::{AudioChunk, AudioFrame},
};

/// A local audio or recognition mode that the service cannot accept.
#[derive(Debug)]
pub struct DeepgramInputError(pub(crate) &'static str);

impl std::fmt::Display for DeepgramInputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for DeepgramInputError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Pcm {
    pub rate: u32,
    pub channels: u16,
}

impl Pcm {
    fn new(rate: u32, channels: u16) -> Result<Self, ChannelError> {
        if rate == 0 || !matches!(channels, 1 | 2) {
            return Err(DeepgramInputError(
                "Deepgram STT requires a positive PCM sample rate and one or two channels",
            )
            .into());
        }
        Ok(Self { rate, channels })
    }

    pub(crate) fn chunk(chunk: &AudioChunk) -> Result<Self, ChannelError> {
        if !matches!(chunk.format.as_str(), "pcm" | "pcm_s16le") {
            return Err(
                DeepgramInputError("Deepgram STT requires decoded 16-bit PCM audio").into(),
            );
        }
        Self::new(chunk.sample_rate, chunk.channels)
    }

    pub(crate) fn frame(frame: &AudioFrame) -> Result<Self, ChannelError> {
        if frame.sample_width != 2 {
            return Err(DeepgramInputError("Deepgram STT requires 16-bit PCM audio").into());
        }
        Self::new(frame.sample_rate, frame.channels)
    }
}

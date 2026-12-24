//! WAV is a file container. A streamed turn always receives headerless packets.
use crate::wire;
use roomkit::ChannelError;

#[derive(Clone, Copy, Debug)]
pub(super) struct Output {
    pub(super) rate: u32,
    pub(super) format: &'static str,
    pub(super) mime: &'static str,
}
impl Output {
    pub(super) fn parse(value: &str) -> Result<Self, ChannelError> {
        let (rate, format, mime) = match value {
            "pcm" | "wav" => (48000, "pcm_s16le", "audio/pcm"),
            "opus" => (48000, "opus", "audio/ogg"),
            "ulaw_8000" | "ulaw" => (8000, "ulaw", "audio/basic"),
            "alaw_8000" | "alaw" => (8000, "alaw", "audio/alaw"),
            _ => {
                let rate = value
                    .strip_prefix("pcm_")
                    .and_then(|n| n.parse().ok())
                    .filter(|&n| wire::pcm_rate(n))
                    .ok_or("unsupported Gradium output format")?;
                (rate, "pcm_s16le", "audio/pcm")
            }
        };
        Ok(Self { rate, format, mime })
    }
}

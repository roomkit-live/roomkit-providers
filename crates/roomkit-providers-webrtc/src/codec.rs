//! Video codec selection and the bitstream fields that RoomKit frames expose.
use rtc::rtp_transceiver::rtp_sender::{RTCRtpCodec, RTCRtpCodecParameters};

pub(super) const CLOCK: u32 = 90_000;

/// A video codec that a call can negotiate. RoomKit carries its encoded pictures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum VideoCodec {
    /// VP8, supported by every WebRTC browser.
    Vp8,
    /// H.264 Baseline or Constrained Baseline, with Annex B access units.
    H264,
}

/// An SDP attribute that belongs to one payload type, such as `rtpmap` or `fmtp`.
fn described<'a>(attributes: &[(&str, &'a str)], key: &str, format: &str) -> Option<&'a str> {
    attributes.iter().find_map(|(name, value)| {
        let (number, value) = value.split_once(' ')?;
        (*name == key && number == format).then_some(value)
    })
}

fn parameters(format: &str, mime_type: &str, fmtp: &str) -> Option<RTCRtpCodecParameters> {
    Some(RTCRtpCodecParameters {
        rtp_codec: RTCRtpCodec {
            mime_type: mime_type.into(),
            clock_rate: CLOCK,
            sdp_fmtp_line: fmtp.into(),
            ..Default::default()
        },
        payload_type: format.parse().ok().filter(|number| *number < 128)?,
    })
}

/// The retransmission format (RFC 4588) of a video payload type. Without it, browsers mix
/// their unrecoverable probing packets into the video stream.
pub(super) fn retransmission(
    payload_type: u8,
    formats: &[String],
    attributes: &[(&str, &str)],
) -> Option<RTCRtpCodecParameters> {
    let repairs = format!("apt={payload_type}");
    formats.iter().find_map(|format| {
        let encoding = described(attributes, "rtpmap", format)?;
        let fmtp = described(attributes, "fmtp", format)?;
        let matches = encoding.eq_ignore_ascii_case("rtx/90000")
            && fmtp.split(';').any(|parameter| parameter.trim() == repairs);
        matches.then(|| parameters(format, "video/rtx", fmtp))?
    })
}

/// What a picture says about itself. Only a VP8 keyframe or H.264 parameter sets give a size.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Picture {
    pub(super) keyframe: bool,
    pub(super) size: Option<(u32, u32)>,
}

impl VideoCodec {
    /// The codec's name in RoomKit video frames.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Vp8 => "vp8",
            Self::H264 => "h264",
        }
    }

    /// The first offered payload type that this transport can packetize.
    pub(super) fn offered(
        self,
        formats: &[String],
        attributes: &[(&str, &str)],
    ) -> Option<RTCRtpCodecParameters> {
        let (mime_type, encoding) = match self {
            Self::Vp8 => ("video/VP8", "VP8/90000"),
            Self::H264 => ("video/H264", "H264/90000"),
        };
        formats.iter().find_map(|format| {
            let fmtp = described(attributes, "fmtp", format).unwrap_or_default();
            let usable = described(attributes, "rtpmap", format)?.eq_ignore_ascii_case(encoding)
                && (self == Self::Vp8 || fragmented_baseline(fmtp));
            usable.then(|| parameters(format, mime_type, fmtp))?
        })
    }

    pub(super) fn inspect(self, data: &[u8]) -> Picture {
        match self {
            Self::Vp8 => vp8(data),
            Self::H264 => h264(data),
        }
    }
}

// Pictures larger than one packet need packetization mode 1.
fn fragmented_baseline(fmtp: &str) -> bool {
    let has = |key: &str, accept: fn(&str) -> bool| {
        fmtp.split(';')
            .filter_map(|parameter| parameter.trim().split_once('='))
            .any(|(name, value)| name.eq_ignore_ascii_case(key) && accept(value))
    };
    has("packetization-mode", |mode| mode == "1")
        && has("profile-level-id", |profile| profile.starts_with("42"))
}

fn vp8(data: &[u8]) -> Picture {
    let keyframe = data.first().is_some_and(|tag| tag & 1 == 0);
    let size = match data {
        [_, _, _, 0x9d, 0x01, 0x2a, w0, w1, h0, h1, ..] if keyframe => {
            // The two high bits of each dimension hold an upscaling hint.
            let side = |low, high| u32::from(u16::from_le_bytes([low, high]) & 0x3fff);
            Some((side(*w0, *w1), side(*h0, *h1)))
        }
        _ => None,
    };
    Picture { keyframe, size }
}

fn h264(data: &[u8]) -> Picture {
    let annex_b = data.starts_with(&[0, 0, 1]) || data.starts_with(&[0, 0, 0, 1]);
    let units = data
        .windows(3)
        .enumerate()
        .filter(|(_, window)| *window == [0, 0, 1])
        .filter_map(|(start, _)| data.get(start + 3..));
    let mut picture = Picture::default();
    for unit in (!annex_b).then_some(data).into_iter().chain(units) {
        match unit.split_first() {
            Some((header, _)) if header & 0x1f == 5 => picture.keyframe = true,
            Some((header, sps)) if header & 0x1f == 7 => picture.size = dimensions(sps),
            _ => (),
        }
    }
    picture
}

struct Bits {
    data: Vec<u8>,
    position: usize,
}
impl Bits {
    /// Read a parameter set without its emulation prevention bytes.
    fn new(unit: &[u8]) -> Self {
        let mut data = Vec::new();
        let mut zeros = 0;
        // A baseline sequence parameter set ends well before this bound.
        for byte in unit.iter().take(256) {
            if zeros >= 2 && *byte == 3 {
                zeros = 0;
                continue;
            }
            zeros = if *byte == 0 { zeros + 1 } else { 0 };
            data.push(*byte);
        }
        Self { data, position: 0 }
    }
    fn bit(&mut self) -> Option<u32> {
        let byte = self.data.get(self.position / 8)?;
        let bit = byte >> (7 - self.position % 8) & 1;
        self.position += 1;
        Some(bit.into())
    }
    fn number(&mut self, bits: u32) -> Option<u32> {
        (0..bits).try_fold(0, |value, _| Some(value << 1 | self.bit()?))
    }
    /// An Exp-Golomb code. Signed fields use the same length and are only skipped.
    fn golomb(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.bit()? == 0 {
            zeros += 1;
            if zeros > 16 {
                return None;
            }
        }
        Some((1 << zeros) - 1 + self.number(zeros)?)
    }
}

/// The cropped picture size of a sequence parameter set (H.264 §7.3.2.1.1).
fn dimensions(sps: &[u8]) -> Option<(u32, u32)> {
    let mut bits = Bits::new(sps);
    let profile = bits.number(8)?;
    // Higher profiles insert chroma fields. They are never negotiated.
    if !matches!(profile, 66 | 77 | 88) {
        return None;
    }
    bits.number(16)?;
    bits.golomb()?;
    bits.golomb()?;
    match bits.golomb()? {
        0 => {
            bits.golomb()?;
        }
        1 => {
            bits.bit()?;
            bits.golomb()?;
            bits.golomb()?;
            for _ in 0..bits.golomb()? {
                bits.golomb()?;
            }
        }
        _ => (),
    }
    bits.golomb()?;
    bits.bit()?;
    let columns = bits.golomb()? + 1;
    let rows = bits.golomb()? + 1;
    let frames_only = bits.bit()?;
    if frames_only == 0 {
        bits.bit()?;
    }
    bits.bit()?;
    let field = 2 - frames_only;
    let (mut width, mut height) = (columns * 16, rows * 16 * field);
    if bits.bit()? == 1 {
        let (left, right) = (bits.golomb()?, bits.golomb()?);
        let (top, bottom) = (bits.golomb()?, bits.golomb()?);
        width = width.checked_sub(2 * (left + right))?;
        height = height.checked_sub(2 * field * (top + bottom))?;
    }
    (width > 0 && height > 0).then_some((width, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_vp8_keyframes() {
        let key = [0x10, 0, 0, 0x9d, 1, 0x2a, 0x80, 0x42, 0xe0, 0x01, 9];
        assert_eq!(
            VideoCodec::Vp8.inspect(&key),
            Picture {
                keyframe: true,
                size: Some((640, 480))
            }
        );
        assert_eq!(
            VideoCodec::Vp8.inspect(&[0x11, 0, 0, 1]),
            Picture::default()
        );
        assert_eq!(VideoCodec::Vp8.inspect(&[]), Picture::default());
    }

    #[test]
    fn reads_h264_access_units_and_bare_units() {
        // x264 baseline, 1920 × 1080: 68 rows of macroblocks cropped by 8 lines.
        let sps = [
            0x67, 0x42, 0xc0, 0x28, 0xd9, 0x00, 0x78, 0x02, 0x27, 0xe5, 0x84, 0x00, 0x00, 0x03,
            0x00, 0x04, 0x00, 0x00, 0x03, 0x00, 0xf0, 0x3c, 0x60, 0xc9, 0x20,
        ];
        let mut unit = vec![0, 0, 0, 1];
        unit.extend(sps);
        unit.extend([0, 0, 0, 1, 0x68, 0xce, 0, 0, 1, 0x65, 0x88]);
        assert_eq!(
            VideoCodec::H264.inspect(&unit),
            Picture {
                keyframe: true,
                size: Some((1920, 1080))
            }
        );
        assert_eq!(VideoCodec::H264.inspect(&sps).size, Some((1920, 1080)));
        assert!(VideoCodec::H264.inspect(&[0x65, 0x88]).keyframe);
        assert_eq!(
            VideoCodec::H264.inspect(&[0, 0, 1, 0x41, 0x9a]),
            Picture::default()
        );
        for end in 0..sps.len() {
            let _cut = VideoCodec::H264.inspect(&sps[..end]);
        }
        let _hostile = VideoCodec::H264.inspect(&[0x67, 66, 0, 0, 0, 0, 1, 0xff, 0xff]);
    }

    #[test]
    fn selects_a_format_that_can_be_fragmented() {
        let formats = ["96", "97", "102", "104", "106", "107"].map(String::from);
        let attributes = [
            ("rtpmap", "96 VP8/90000"),
            ("rtpmap", "97 rtx/90000"),
            ("fmtp", "97 apt=96"),
            ("rtpmap", "102 H264/90000"),
            ("fmtp", "102 packetization-mode=0;profile-level-id=42e01f"),
            ("rtpmap", "104 H264/90000"),
            ("fmtp", "104 packetization-mode=1;profile-level-id=64001f"),
            ("rtpmap", "106 H264/90000"),
            ("fmtp", "106 packetization-mode=1;profile-level-id=42e01f"),
            ("rtpmap", "107 rtx/90000"),
            ("fmtp", "107 apt=106"),
        ];
        let payload =
            |codec: VideoCodec| codec.offered(&formats, &attributes).unwrap().payload_type;
        assert_eq!(payload(VideoCodec::Vp8), 96);
        assert_eq!(payload(VideoCodec::H264), 106);
        assert!(
            VideoCodec::H264
                .offered(&formats[..4], &attributes)
                .is_none()
        );
        let repair = |pt| retransmission(pt, &formats, &attributes).map(|codec| codec.payload_type);
        assert_eq!(
            (repair(96), repair(106), repair(104)),
            (Some(97), Some(107), None)
        );
    }
}

//! Validate the offered audio section and use its negotiated dynamic payload type.
use roomkit::ChannelError;
use webrtc::peer_connection::RTCSessionDescription;

pub(super) struct Offer {
    pub(super) remote: RTCSessionDescription,
    pub(super) payload: u8,
    pub(super) messages: bool,
}

impl Offer {
    pub(super) fn parse(sdp: String) -> Result<Self, ChannelError> {
        if sdp.len() > 128 * 1024 {
            return Err("WebRTC offer exceeds 128 KiB".into());
        }
        let remote = RTCSessionDescription::offer(sdp).map_err(|_| "invalid WebRTC offer")?;
        let description = remote.unmarshal().map_err(|_| "invalid WebRTC SDP")?;
        let mut payload = None;
        let mut messages = false;
        for media in &description.media_descriptions {
            match media.media_name.media.as_str() {
                "audio" if payload.is_none() && media.media_name.port.value != 0 => {
                    if media
                        .attributes
                        .iter()
                        .any(|a| matches!(a.key.as_str(), "inactive" | "sendonly" | "recvonly"))
                    {
                        return Err("WebRTC voice requires bidirectional audio".into());
                    }
                    payload = media
                        .attributes
                        .iter()
                        .filter(|a| a.key == "rtpmap")
                        .filter_map(|a| a.value.as_deref()?.split_once(' '))
                        .find_map(|(pt, encoding)| {
                            let number = pt.parse::<u8>().ok()?;
                            (number < 128
                                && encoding.eq_ignore_ascii_case("opus/48000/2")
                                && media.media_name.formats.iter().any(|f| f == pt))
                            .then_some(number)
                        });
                    if payload.is_none() {
                        return Err("WebRTC voice requires Opus at 48 kHz".into());
                    }
                }
                "application" if !messages => messages = true,
                _ => return Err("expected one audio track and an optional data channel".into()),
            }
        }
        Ok(Self {
            remote,
            payload: payload.ok_or("missing WebRTC audio track")?,
            messages,
        })
    }
}

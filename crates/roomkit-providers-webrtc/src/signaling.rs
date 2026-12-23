//! Validate the offered media sections and use their negotiated dynamic payload types.
use super::{
    codec::{VideoCodec, retransmission},
    video::Source,
};
use roomkit::ChannelError;
use rtc::{rtp_transceiver::rtp_sender::RTCRtpCodecParameters, sdp::MediaDescription};
use webrtc::peer_connection::RTCSessionDescription;

/// One offered video section.
pub(super) struct Section {
    pub(super) source: Source,
    pub(super) mid: String,
    /// A disabled section keeps its place in the answer and carries nothing.
    pub(super) active: bool,
    /// Whether the participant can display video from RoomKit.
    pub(super) receives: bool,
}

/// The video of a call. All its sections use one codec.
pub(super) struct OfferedVideo {
    pub(super) codec: VideoCodec,
    pub(super) parameters: RTCRtpCodecParameters,
    pub(super) retransmission: Option<RTCRtpCodecParameters>,
    pub(super) sections: Vec<Section>,
}
impl OfferedVideo {
    /// Select the host's preferred codec among those that every section offers.
    /// Disabled sections alone leave an audio call.
    fn parse(
        offered: &[&MediaDescription],
        codecs: &[VideoCodec],
        screen: bool,
    ) -> Result<Option<Self>, ChannelError> {
        if offered.len() > if screen { 2 } else { 1 } {
            return Err("more video tracks than this WebRTC call accepts".into());
        }
        let media: Vec<_> = offered
            .iter()
            .map(|media| (media, attributes(media)))
            .collect();
        let sections: Vec<_> = media
            .iter()
            .zip([Source::Camera, Source::Screen])
            .map(|((media, attributes), source)| {
                let has = |key: &str| attributes.iter().any(|(name, _)| *name == key);
                // Bundled sections can share the port of the first one and announce zero.
                let rejected = media.media_name.port.value == 0 && !has("bundle-only");
                if has("simulcast") {
                    return Err("simulcast video is not supported");
                }
                let mid = attributes.iter().find(|(name, _)| *name == "mid");
                Ok(Section {
                    source,
                    mid: mid.map(|(_, mid)| (*mid).to_owned()).unwrap_or_default(),
                    active: !has("inactive") && !rejected,
                    receives: !has("sendonly"),
                })
            })
            .collect::<Result<_, _>>()?;
        if sections.iter().all(|section| !section.active) {
            return Ok(None);
        }
        if codecs.is_empty() {
            return Err("this WebRTC call does not accept video".into());
        }
        let active = || {
            media
                .iter()
                .zip(&sections)
                .filter(|(_, section)| section.active)
        };
        let (codec, parameters, retransmission) = codecs
            .iter()
            .find_map(|codec| {
                let mut formats = active().map(|((media, attributes), _)| {
                    let formats = &media.media_name.formats;
                    let parameters = codec.offered(formats, attributes)?;
                    let repair = retransmission(parameters.payload_type, formats, attributes);
                    Some((*codec, parameters, repair))
                });
                let first = formats.next()??;
                let shared = formats.all(|other| {
                    other.is_some_and(|(_, other, _)| other.payload_type == first.1.payload_type)
                });
                shared.then_some(first)
            })
            .ok_or("no accepted video codec in the WebRTC offer")?;
        Ok(Some(Self {
            codec,
            parameters,
            retransmission,
            sections,
        }))
    }
}

fn attributes(media: &MediaDescription) -> Vec<(&str, &str)> {
    media
        .attributes
        .iter()
        .map(|a| (a.key.as_str(), a.value.as_deref().unwrap_or_default()))
        .collect()
}

pub(super) struct Offer {
    pub(super) remote: RTCSessionDescription,
    pub(super) payload: u8,
    pub(super) messages: bool,
    pub(super) video: Option<OfferedVideo>,
}

impl Offer {
    pub(super) fn parse(
        sdp: String,
        codecs: &[VideoCodec],
        screen: bool,
    ) -> Result<Self, ChannelError> {
        if sdp.len() > 128 * 1024 {
            return Err("WebRTC offer exceeds 128 KiB".into());
        }
        let remote = RTCSessionDescription::offer(sdp).map_err(|_| "invalid WebRTC offer")?;
        let description = remote.unmarshal().map_err(|_| "invalid WebRTC SDP")?;
        let mut payload = None;
        let mut messages = false;
        let mut videos = Vec::new();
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
                "video" => videos.push(media),
                "application" if !messages => messages = true,
                _ => {
                    return Err(
                        "expected one audio track, video tracks and an optional data channel"
                            .into(),
                    );
                }
            }
        }
        Ok(Self {
            remote,
            payload: payload.ok_or("missing WebRTC audio track")?,
            messages,
            video: OfferedVideo::parse(&videos, codecs, screen)?,
        })
    }
}

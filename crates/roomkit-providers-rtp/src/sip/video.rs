//! Incoming video negotiation shares admission and lifetime with the audio dialog.
use super::{SipVoiceBackend, SipVoiceBackendOptions, media};
use crate::{
    transport::Sockets,
    video::{Combined, Config, Pending, Support, Track},
};
use aiortp::video::Codec;
use aiosipua::sdp::{SdpMessage, Video};
use roomkit::{ChannelError, model::Metadata};
use serde_json::json;
use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
};

/// SIP phone that can answer invitations containing audio and video.
pub type SipVideoBackend = Combined<SipVoiceBackend>;

/// SIP voice settings and the video codecs allowed in an incoming offer.
#[derive(Clone, Debug)]
pub struct SipVideoBackendOptions {
    /// Listener, authentication and media settings. The port budget is shared.
    pub voice: SipVoiceBackendOptions,
    /// Accepted video encodings. Defaults to H264. VP8 and VP9 are optional.
    pub supported_video_codecs: Vec<String>,
}

impl Default for SipVideoBackendOptions {
    fn default() -> Self {
        Self {
            voice: SipVoiceBackendOptions::default(),
            supported_video_codecs: vec!["H264".into()],
        }
    }
}

impl SipVideoBackend {
    /// Create a listener. As on the voice backend, call `start` before use.
    pub fn new(options: SipVideoBackendOptions) -> Self {
        let phone = Arc::new(SipVoiceBackend::new(options.voice));
        let codecs = if options.supported_video_codecs.is_empty() {
            vec!["H264".into()]
        } else {
            options.supported_video_codecs
        };
        Self::with_video(&phone, &phone.rtp, Config::Sip(codecs), "SIP-AV")
    }
}

fn codec(name: &str) -> Option<Codec> {
    match name.to_ascii_lowercase().as_str() {
        "h264" => Some(Codec::H264),
        "vp8" => Some(Codec::Vp8),
        "vp9" => Some(Codec::Vp9),
        _ => None,
    }
}

pub(super) struct Reservation {
    sockets: Sockets,
    pub settings: Video,
}

impl Reservation {
    pub(super) fn reserve(
        options: &SipVoiceBackendOptions,
        support: Option<&Support>,
        offer: Option<&SdpMessage>,
        bind: IpAddr,
    ) -> Result<Option<Self>, ChannelError> {
        let Some(Config::Sip(encodings)) = support.map(|s| &s.config) else {
            return Ok(None);
        };
        let Some(line) = offer.and_then(|s| s.media("video")).filter(|m| m.port != 0) else {
            return Ok(None);
        };
        let sockets = options.allocator().bind(bind)?;
        let mut settings = Video::new(sockets.media.local_addr()?.port().into());
        settings.encodings = encodings
            .iter()
            .filter(|name| codec(name).is_some() && line.proto.eq_ignore_ascii_case("RTP/AVP"))
            .cloned()
            .collect();
        Ok(Some(Self { sockets, settings }))
    }

    pub(super) fn finish(
        self,
        options: &SipVoiceBackendOptions,
        peer: SocketAddr,
        offer: &SdpMessage,
        chosen: Option<i64>,
        id: &str,
    ) -> Result<Option<Pending>, ChannelError> {
        let destination = media::peer_address(options, peer, offer, "video")?;
        let Some(pt) = chosen else { return Ok(None) };
        let encoding = mapping(offer, pt)?;
        self.sockets.connect(destination)?;
        let metadata = Metadata::from_iter([
            ("backend".into(), json!("sip-av")),
            ("call_id".into(), json!(id)),
            (
                "video_remote_addr".into(),
                json!([destination.ip(), destination.port()]),
            ),
        ]);
        Ok(Some(Pending::open(
            self.sockets,
            encoding,
            u8::try_from(pt)?,
            90000,
            metadata,
        )?))
    }
}

fn mapping(sdp: &SdpMessage, pt: i64) -> Result<Codec, ChannelError> {
    let line = sdp.media("video").ok_or("missing video")?;
    if !line.proto.eq_ignore_ascii_case("RTP/AVP")
        || !line.formats.contains(&pt.to_string())
        || !(96..=127).contains(&pt)
    {
        return Err("invalid SIP video payload type".into());
    }
    line.codecs
        .iter()
        .find(|c| c.payload_type == pt && c.clock_rate == 90000)
        .and_then(|c| codec(&c.encoding_name))
        .ok_or_else(|| "invalid SIP video mapping".into())
}

pub(super) fn destination(
    options: &SipVoiceBackendOptions,
    peer: SocketAddr,
    sdp: &SdpMessage,
    track: &Track,
) -> Result<Option<SocketAddr>, ChannelError> {
    let Some((host, port)) = sdp.rtp_address("video") else {
        return Ok(None);
    };
    if port == 0 || host.parse::<IpAddr>()?.is_unspecified() {
        return Ok(None);
    }
    let (pt, encoding) = track.format();
    if mapping(sdp, i64::from(pt))? != encoding {
        return Err("cannot change the negotiated video codec".into());
    }
    Ok(Some(media::peer_address(options, peer, sdp, "video")?))
}

//! Reserve the advertised ports before signaling and hand the bound pair
//! to the existing RTP transport without a close/rebind window.
use super::{Dial, SipVoiceBackendOptions};
use crate::{
    media::{Format, Receiver, Transport},
    transport::Sockets,
};
use aiosipua::{
    call::IncomingCall,
    headers::Address,
    sdp::{Audio, Codec, SdpMessage, Session},
};
use roomkit::{
    ChannelError,
    model::{ChannelId, Metadata, ParticipantId, RoomId},
    voice::{VoiceSession, VoiceSessionOptions, VoiceSessionState},
};
use serde_json::json;
use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::Duration,
};

fn codec(pt: u8) -> Result<Codec, ChannelError> {
    let name = match pt {
        9 => "G722",
        8 => "PCMA",
        0 => "PCMU",
        _ => return Err("unsupported SIP audio payload type".into()),
    };
    Ok(Codec::new(pt.into(), name, 8000))
}

fn local(options: &SipVoiceBackendOptions, sockets: &Sockets) -> Result<Session, ChannelError> {
    let ip = options
        .advertised_ip
        .unwrap_or(sockets.media.local_addr()?.ip());
    let mut session = Session::new(
        &ip.to_string(),
        &uuid::Uuid::new_v4().as_fields().0.to_string(),
    );
    session.name.clone_from(&options.server_name);
    Ok(session)
}

pub(super) fn offer(
    options: &SipVoiceBackendOptions,
    sockets: &Sockets,
    pt: u8,
) -> Result<SdpMessage, ChannelError> {
    Ok(local(options, sockets)?.audio_offer(
        sockets.media.local_addr()?.port().into(),
        &codec(pt)?,
        options.dtmf_payload_type.into(),
        20,
    ))
}

fn telephone(sdp: &SdpMessage) -> Option<u8> {
    let audio = sdp.media("audio")?;
    let dtmf = audio.codecs.iter().find(|c| {
        c.encoding_name.eq_ignore_ascii_case("telephone-event")
            && c.clock_rate == 8000
            && (96..=127).contains(&c.payload_type)
            && audio.formats.contains(&c.payload_type.to_string())
    })?;
    u8::try_from(dtmf.payload_type).ok()
}

pub(super) struct Media {
    pub session: Arc<VoiceSession>,
    pub transport: Arc<Transport>,
    pub receiver: Receiver,
    pub video: Option<crate::video::Pending>,
}

impl Media {
    pub(super) fn incoming(
        options: &SipVoiceBackendOptions,
        call: &IncomingCall,
        peer: SocketAddr,
        sockets: Sockets,
        video: Option<super::video::Reservation>,
    ) -> Result<(Self, SdpMessage), ChannelError> {
        let offer = call.offer.as_ref().ok_or("no SDP offer")?;
        let mut audio = Audio::new(sockets.media.local_addr()?.port().into());
        audio.payloads = options
            .supported_codecs
            .iter()
            .copied()
            .map(i64::from)
            .collect();
        let dtmf = telephone(offer);
        audio.dtmf = i64::from(dtmf.unwrap_or(0));
        let agreed = local(options, &sockets)?.negotiate(
            offer,
            Some(&audio),
            video.as_ref().map(|v| &v.settings),
        )?;
        let pt = u8::try_from(agreed.audio.ok_or("missing audio offer")?)?;
        let session = incoming_session(call, pt)?;
        let mut media = Self::open(options, session, sockets, offer, peer, pt, dtmf)?;
        if let Some(video) = video {
            media.video = video.finish(options, peer, offer, agreed.video, &call.dialog.call_id)?;
            crate::lock(&media.session.metadata)
                .insert("has_video".into(), json!(media.video.is_some()));
        }
        Ok((media, agreed.answer))
    }

    pub(super) fn outgoing(
        options: &SipVoiceBackendOptions,
        dial: &Dial,
        id: &str,
        answer: &SdpMessage,
        sockets: Sockets,
    ) -> Result<Self, ChannelError> {
        let dtmf = telephone(answer).filter(|pt| *pt == options.dtmf_payload_type);
        let room = match &dial.options.room_id {
            Some(room) => room.clone(),
            None => RoomId::new(id)?,
        };
        let mut metadata = base(id, &room, dial.options.codec);
        metadata.insert("direction".into(), json!("outbound"));
        metadata.insert("caller".into(), json!(dial.from));
        metadata.insert("callee".into(), json!(dial.to));
        let session = VoiceSession::new(
            id.into(),
            room,
            ParticipantId::new(&dial.to)?,
            ChannelId::new(&dial.options.channel_id)?,
            active(metadata),
        );
        Self::open(
            options,
            Arc::new(session),
            sockets,
            answer,
            dial.peer,
            dial.options.codec,
            dtmf,
        )
    }

    fn open(
        options: &SipVoiceBackendOptions,
        session: Arc<VoiceSession>,
        sockets: Sockets,
        sdp: &SdpMessage,
        peer: SocketAddr,
        pt: u8,
        dtmf: Option<u8>,
    ) -> Result<Self, ChannelError> {
        sockets.connect(destination(options, peer, sdp, pt)?)?;
        let (transport, receiver) = Transport::open(
            Format::sip(pt, dtmf, options.audio)?,
            sockets,
            Duration::from_secs(5),
        )?;
        Ok(Self {
            session,
            transport,
            receiver,
            video: None,
        })
    }
}

pub(super) fn incoming_id(call: &IncomingCall) -> &str {
    call.invite
        .first("x-session-id")
        .filter(|v| !v.is_empty())
        .unwrap_or(&call.dialog.call_id)
}

fn base(id: &str, room: &RoomId, pt: u8) -> Metadata {
    let rate = crate::media::pcm_rate(pt, 8000);
    Metadata::from_iter([
        ("backend".into(), json!("sip")),
        ("call_id".into(), json!(id)),
        ("room_id".into(), json!(room)),
        ("payload_type".into(), json!(pt)),
        ("input_sample_rate".into(), json!(rate)),
        ("output_sample_rate".into(), json!(rate)),
        ("codec_sample_rate".into(), json!(rate)),
    ])
}

fn active(metadata: Metadata) -> VoiceSessionOptions {
    VoiceSessionOptions {
        metadata,
        state: VoiceSessionState::Active,
        ..VoiceSessionOptions::default()
    }
}

fn incoming_session(call: &IncomingCall, pt: u8) -> Result<Arc<VoiceSession>, ChannelError> {
    let id = &call.dialog.call_id;
    let from = Address::parse(call.invite.first("from").ok_or("missing caller")?);
    let room = RoomId::new(
        call.invite
            .first("x-room-id")
            .filter(|v| !v.is_empty())
            .unwrap_or(id),
    )?;
    let participant = call
        .invite
        .first("x-session-id")
        .filter(|v| !v.is_empty())
        .unwrap_or(&call.dialog.remote_uri);
    let headers: Metadata = call
        .invite
        .headers
        .iter()
        .filter(|(k, _)| k.get(..2).is_some_and(|v| v.eq_ignore_ascii_case("x-")))
        .map(|(k, v)| (k.clone(), json!(v)))
        .collect();
    let mut metadata = base(id, &room, pt);
    metadata.extend([
        ("caller".into(), json!(call.dialog.remote_uri)),
        ("callee".into(), json!(call.dialog.local_uri)),
        ("caller_user".into(), json!(from.uri.user)),
        ("caller_display_name".into(), json!(from.display_name)),
        ("x_headers".into(), json!(headers)),
    ]);
    Ok(Arc::new(VoiceSession::new(
        incoming_id(call).into(),
        room,
        ParticipantId::new(participant)?,
        ChannelId::new("voice")?,
        active(metadata),
    )))
}

pub(super) fn peer_address(
    options: &SipVoiceBackendOptions,
    peer: SocketAddr,
    sdp: &SdpMessage,
    kind: &str,
) -> Result<SocketAddr, ChannelError> {
    let (host, port) = sdp.rtp_address(kind).ok_or("missing media address")?;
    let ip = host.parse::<IpAddr>()?;
    let port = u16::try_from(port)?;
    // A valid SIP credential does not authorize redirection to arbitrary third parties.
    let relay = options
        .trusted_media_ips
        .as_ref()
        .is_some_and(|ips| ips.contains(&ip));
    if ip != peer.ip() && !relay {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "untrusted SIP media destination",
        )
        .into());
    }
    if matches!(port, 0 | u16::MAX) {
        return Err("invalid SIP media destination".into());
    }
    Ok(SocketAddr::new(ip, port))
}

fn destination(
    options: &SipVoiceBackendOptions,
    peer: SocketAddr,
    sdp: &SdpMessage,
    pt: u8,
) -> Result<SocketAddr, ChannelError> {
    let audio = sdp.media("audio").ok_or("missing audio stream")?;
    let expected = codec(pt)?;
    if !audio.proto.eq_ignore_ascii_case("RTP/AVP")
        || !audio.formats.contains(&pt.to_string())
        || !audio.codecs.iter().any(|c| {
            c.payload_type == i64::from(pt)
                && c.encoding_name
                    .eq_ignore_ascii_case(&expected.encoding_name)
                && c.clock_rate == 8000
                && c.channels.unwrap_or(1) == 1
        })
    {
        return Err("invalid SIP audio mapping".into());
    }
    peer_address(options, peer, sdp, "audio")
}

/// The original outbound offer may list telephone events the peer declined.
/// Only advertise mappings that the running RTP transport actually handles.
pub(super) fn refresh_sdp(
    local: SdpMessage,
    transport: &Transport,
) -> Result<SdpMessage, ChannelError> {
    let (pt, dtmf) = transport.payloads();
    if telephone(&local) == dtmf {
        return Ok(local);
    }
    let (host, port) = local
        .rtp_address("audio")
        .ok_or("missing local RTP address")?;
    let mut session = Session::new(host, &local.origin.session_id);
    session.name.clone_from(&local.session_name);
    Ok(session.audio_offer(port, &codec(pt)?, dtmf.unwrap_or(0).into(), 20))
}

pub(super) fn update(
    options: &SipVoiceBackendOptions,
    peer: SocketAddr,
    sdp: &SdpMessage,
    call: &crate::Call,
) -> Result<(), ChannelError> {
    // Validate both destinations before changing either connected socket.
    let video = if let Some(track) = &call.video {
        super::video::destination(options, peer, sdp, track)?.map(|addr| (track, addr))
    } else {
        None
    };
    let (pt, dtmf) = call.transport.payloads();
    let (host, port) = sdp.rtp_address("audio").ok_or("missing media address")?;
    let previous = if port == 0 || host.parse::<IpAddr>()?.is_unspecified() {
        None
    } else {
        if dtmf.is_some() && telephone(sdp) != dtmf {
            return Err("cannot change the negotiated telephone-event mapping".into());
        }
        Some(
            call.transport
                .retarget(destination(options, peer, sdp, pt)?)?,
        )
    };
    if let Some((track, addr)) = video
        && let Err(error) = track.retarget(addr)
    {
        if let Some(previous) = previous {
            call.transport.retarget(previous)?;
        }
        return Err(error);
    }
    Ok(())
}

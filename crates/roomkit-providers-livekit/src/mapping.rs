//! Use the same provenance and track labels for service and RTC notifications.
use super::LiveKitConfig;
use livekit::{
    participant::ParticipantKind,
    prelude::{RemoteParticipant, RemoteTrackPublication},
};
use livekit_protocol::{
    ParticipantInfo, ParticipantPermission, TrackInfo, TrackSource, TrackType,
    participant_info::Kind,
};
use livekit_token::VideoGrants;
use roomkit::{
    ChannelError, ConferenceCapability as Cap, ConferenceGrants, ConferenceParticipant,
    ConferenceTrack, TrackKind,
    model::{Metadata, ParticipantId, RoomId, Timestamp},
};
use serde_json::json;

pub(super) fn capabilities(config: &LiveKitConfig) -> Cap {
    let mut result =
        Cap::SCREEN_SHARE | Cap::ACTIVE_SPEAKER | Cap::CONNECTION_QUALITY | Cap::BOT_GRANT_UPDATE;
    if config.remote_unmute {
        result = result | Cap::REMOTE_UNMUTE;
    }
    if config.sip_gateway {
        result = result | Cap::SIP_GATEWAY;
    }
    result
}

fn sources(g: ConferenceGrants) -> impl Iterator<Item = TrackSource> {
    [
        (g.publish_audio, TrackSource::Microphone),
        (g.publish_video, TrackSource::Camera),
        (g.publish_screen_share, TrackSource::ScreenShare),
        (g.publish_screen_share_audio, TrackSource::ScreenShareAudio),
    ]
    .into_iter()
    .filter_map(|(allowed, src)| allowed.then_some(src))
}

pub(super) fn grants(room: &RoomId, g: ConferenceGrants, data: bool) -> VideoGrants {
    let sources: Vec<_> = sources(g).map(|s| s.as_str_name().to_lowercase()).collect();
    VideoGrants {
        room: room.to_string(),
        room_join: true,
        room_admin: g.moderate,
        hidden: g.hidden,
        can_publish: Some(!sources.is_empty()),
        can_publish_sources: sources,
        can_subscribe: Some(g.subscribe),
        can_publish_data: Some(data),
        ..Default::default()
    }
}

pub(super) fn permission(g: ConferenceGrants) -> ParticipantPermission {
    let sources: Vec<_> = sources(g).map(i32::from).collect();
    ParticipantPermission {
        can_publish: !sources.is_empty(),
        can_publish_sources: sources,
        can_subscribe: g.subscribe,
        can_publish_data: false,
        hidden: g.hidden,
        ..Default::default()
    }
}

pub(super) fn participant(
    room: &RoomId,
    p: ParticipantInfo,
) -> Result<ConferenceParticipant, ChannelError> {
    let id = ParticipantId::new(p.identity.clone())?;
    let kind = Kind::try_from(p.kind).ok();
    let label = format!(
        "PARTICIPANT_KIND_{}",
        kind.map_or("UNKNOWN", |k| k.as_str_name())
    );
    let mut record = ConferenceParticipant::new(id);
    let millis = if p.joined_at_ms > 0 {
        p.joined_at_ms
    } else {
        p.joined_at.saturating_mul(1000)
    };
    if millis > 0 {
        record.connected_at = Timestamp::from_unix_millis(millis)?;
    }
    let mut asserted = Metadata::from_iter([
        ("livekit.sid".into(), json!(p.sid)),
        ("livekit.kind".into(), json!(label)),
    ]);
    for (k, v) in p.attributes {
        // A browser can supply the same key as the SIP gateway.
        if kind == Some(Kind::Sip) && k.starts_with("sip.") {
            asserted.insert(k.clone(), json!(v));
        }
        record.metadata.insert(k, json!(v));
    }
    record.metadata.extend(asserted.clone());
    record.asserted_metadata = Some(asserted);
    if !p.name.is_empty() {
        record.metadata.insert("livekit.name".into(), json!(p.name));
        record.display_name = Some(p.name);
    }
    if !p.metadata.is_empty() {
        record
            .metadata
            .insert("livekit.metadata".into(), json!(p.metadata));
    }
    record.tracks = p
        .tracks
        .into_iter()
        .filter_map(|info| track(room, &record.participant_id, info))
        .collect();
    Ok(record)
}

fn track(room: &RoomId, id: &ParticipantId, t: TrackInfo) -> Option<ConferenceTrack> {
    let source = t.source();
    let kind = match TrackType::try_from(t.r#type).ok()? {
        TrackType::Audio => TrackKind::Audio,
        TrackType::Video if source == TrackSource::ScreenShare => TrackKind::ScreenShare,
        TrackType::Video => TrackKind::Video,
        TrackType::Data => return None,
    };
    let label = match source {
        TrackSource::ScreenShare => "SOURCE_SCREENSHARE".into(),
        TrackSource::ScreenShareAudio => "SOURCE_SCREENSHARE_AUDIO".into(),
        TrackSource::Camera | TrackSource::Microphone | TrackSource::Unknown => {
            format!("SOURCE_{}", source.as_str_name())
        }
    };
    let mut record = ConferenceTrack::new(t.sid, room.clone(), id.clone(), kind);
    record.muted = t.muted;
    record.metadata.insert("sid".into(), json!(record.id));
    record.metadata.insert("source".into(), json!(label));
    if !t.name.is_empty() {
        record.metadata.insert("name".into(), json!(t.name));
    }
    if !t.mime_type.is_empty() {
        record
            .metadata
            .insert("mime_type".into(), json!(t.mime_type));
    }
    Some(record)
}

pub(super) fn remote(
    room: &RoomId,
    p: &RemoteParticipant,
) -> Result<ConferenceParticipant, ChannelError> {
    let kind = match p.kind() {
        ParticipantKind::Standard => Kind::Standard,
        ParticipantKind::Ingress => Kind::Ingress,
        ParticipantKind::Egress => Kind::Egress,
        ParticipantKind::Sip => Kind::Sip,
        ParticipantKind::Agent => Kind::Agent,
        ParticipantKind::Connector => Kind::Connector,
        ParticipantKind::Bridge => Kind::Bridge,
    };
    participant(
        room,
        ParticipantInfo {
            sid: p.sid().to_string(),
            identity: p.identity().to_string(),
            kind: kind.into(),
            name: p.name(),
            metadata: p.metadata(),
            attributes: p.attributes(),
            joined_at_ms: p.joined_at(),
            ..Default::default()
        },
    )
}

pub(super) fn publication(
    room: &RoomId,
    p: &RemoteParticipant,
    t: &RemoteTrackPublication,
) -> Option<ConferenceTrack> {
    let id = ParticipantId::new(p.identity().to_string()).ok()?;
    track(
        room,
        &id,
        TrackInfo {
            sid: t.sid().to_string(),
            source: TrackSource::from(t.source()).into(),
            r#type: TrackType::from(t.kind()).into(),
            name: t.name(),
            mime_type: t.mime_type(),
            muted: t.is_muted(),
            ..Default::default()
        },
    )
}

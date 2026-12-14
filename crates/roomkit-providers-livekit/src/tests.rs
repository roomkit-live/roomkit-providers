//! Offline control-plane and identity checks.
use super::*;
use livekit_protocol::{
    ParticipantInfo, TrackInfo, TrackSource, TrackType, participant_info::Kind,
};
use livekit_token::TokenVerifier;
use roomkit::{TrackKind, model::Timestamp};
use std::{collections::BTreeMap, time::Duration};
use uuid::Uuid;

fn settings() -> LiveKitConfig {
    LiveKitConfig {
        url: Some("ws://127.0.0.1:7880".into()),
        api_key: Some(Uuid::new_v4().simple().to_string()),
        api_secret: Some(Uuid::new_v4().simple().to_string()),
        ..LiveKitConfig::default()
    }
}

#[test]
fn credentials_and_join_claims_are_scoped() -> Result<(), ChannelError> {
    let config = settings();
    let key = config.api_key.as_deref().ok_or("key")?;
    let secret = config.api_secret.as_deref().ok_or("secret")?;
    let verifier = TokenVerifier::with_api_key(key, secret);
    let backend = LiveKitConferenceBackend::new(config.clone())?;
    let debug = format!("{backend:?} {config:?}");
    assert!(!debug.contains(key) && !debug.contains(secret));
    let room = RoomId::new("meeting")?;
    let options = BackendMintAccessOptions {
        display_name: Some("Guest".into()),
        attributes: Some(BTreeMap::from([("seat".into(), "1".into())])),
    };
    let access =
        backend
            .server
            .access(&room, "guest", ConferenceGrants::default(), options, true)?;
    let claims = verifier.verify(&access.token)?;
    assert_eq!(claims.sub, "guest");
    assert_eq!(claims.name, "Guest");
    assert_eq!(claims.attributes["seat"], "1");
    assert_eq!(claims.video.room, "meeting");
    assert!(claims.video.room_join && claims.video.can_publish_data());
    assert!(!claims.video.room_admin && !claims.video.can_update_own_metadata.unwrap_or(false));
    assert_eq!(
        claims.video.can_publish_sources,
        ["microphone", "camera", "screen_share"]
    );
    assert!((900..=901).contains(&(claims.exp - claims.nbf)));
    assert!(access.expires_at.is_some());
    let access = backend.server.access(
        &room,
        "bot",
        ConferenceGrants::observer(),
        BackendMintAccessOptions::default(),
        false,
    )?;
    let claims = verifier.verify(&access.token)?;
    assert!(claims.video.hidden && claims.video.can_subscribe());
    assert!(!claims.video.can_publish() && !claims.video.can_publish_data());
    assert_eq!(claims.video.can_publish_sources, Vec::<String>::new());
    Ok(())
}

#[test]
fn grant_update_and_token_allow_exactly_the_same_sources() -> Result<(), ChannelError> {
    let room = RoomId::new("meeting")?;
    for mask in 0..16 {
        let permissions = ConferenceGrants {
            publish_audio: mask & 1 != 0,
            publish_video: mask & 2 != 0,
            publish_screen_share: mask & 4 != 0,
            publish_screen_share_audio: mask & 8 != 0,
            subscribe: false,
            moderate: true,
            hidden: true,
        };
        let token = mapping::grants(&room, permissions, false);
        let update = mapping::permission(permissions);
        assert!(token.room_admin && token.hidden && update.hidden);
        assert!(!update.can_subscribe && !token.can_subscribe() && !update.can_publish_data);
        assert_eq!(token.can_publish(), mask != 0);
        assert_eq!(update.can_publish, token.can_publish());
        for (i, source) in [
            TrackSource::Microphone,
            TrackSource::Camera,
            TrackSource::ScreenShare,
            TrackSource::ScreenShareAudio,
        ]
        .iter()
        .enumerate()
        {
            let enabled = mask & (1 << i) != 0;
            assert_eq!(
                token
                    .can_publish_sources
                    .contains(&source.as_str_name().to_lowercase()),
                enabled
            );
            assert_eq!(
                update.can_publish_sources.contains(&i32::from(*source)),
                enabled
            );
        }
    }
    Ok(())
}

#[test]
fn only_a_server_identified_sip_participant_can_assert_a_number() -> Result<(), ChannelError> {
    let room = RoomId::new("room")?;
    for kind in [Kind::Standard, Kind::Sip] {
        let mut info = ParticipantInfo {
            sid: "PA_1".into(),
            identity: "guest".into(),
            name: "Guest".into(),
            kind: kind.into(),
            joined_at_ms: 1_790_000_000_123,
            joined_at: 1_790_000_000,
            ..ParticipantInfo::default()
        };
        for key in [
            "livekit.sid",
            "phone_number",
            "sip.phoneNumber",
            "livekit.kind",
        ] {
            info.attributes.insert(key.into(), "client".into());
        }
        let participant = mapping::participant(&room, info)?;
        assert_eq!(
            participant.connected_at,
            Timestamp::from_unix_millis(1_790_000_000_123)?
        );
        assert_eq!(participant.display_name.as_deref(), Some("Guest"));
        assert_eq!(participant.metadata["livekit.sid"], "PA_1");
        let asserted = participant.asserted_metadata.ok_or("assertions")?;
        assert_eq!(asserted.contains_key("sip.phoneNumber"), kind == Kind::Sip);
        assert!(!asserted.contains_key("phone_number"));
        assert_ne!(asserted["livekit.kind"], "client");
    }
    Ok(())
}

#[test]
fn separate_screen_share_audio_from_video_and_ignore_data() -> Result<(), ChannelError> {
    let room = RoomId::new("room")?;
    let tracks = [
        (TrackType::Audio, TrackSource::ScreenShareAudio),
        (TrackType::Video, TrackSource::ScreenShare),
        (TrackType::Video, TrackSource::Camera),
        (TrackType::Data, TrackSource::Unknown),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (kind, source))| TrackInfo {
        sid: format!("TR_{i}"),
        r#type: kind.into(),
        source: source.into(),
        muted: true,
        ..TrackInfo::default()
    })
    .collect();
    let guest = mapping::participant(
        &room,
        ParticipantInfo {
            identity: "guest".into(),
            tracks,
            ..ParticipantInfo::default()
        },
    )?;
    assert_eq!(guest.tracks.len(), 3);
    assert_eq!(
        guest.tracks[0].metadata["source"],
        "SOURCE_SCREENSHARE_AUDIO"
    );
    assert_eq!(guest.tracks[0].kind, TrackKind::Audio);
    assert_eq!(guest.tracks[1].kind, TrackKind::ScreenShare);
    assert_eq!(guest.tracks[2].kind, TrackKind::Video);
    assert!(
        guest
            .tracks
            .iter()
            .all(|t| t.room_id == room && t.participant_id == guest.participant_id && t.muted)
    );
    Ok(())
}

#[tokio::test]
async fn unsupported_operations_fail_before_network_io() -> Result<(), ChannelError> {
    let room = RoomId::new("meeting")?;
    let backend = LiveKitConferenceBackend::new(settings())?;
    assert!(backend.unmute_track(&room, "track").await.is_err());
    assert!(
        backend
            .ensure_room(
                &room,
                EnsureRoomOptions {
                    e2ee: true,
                    ..EnsureRoomOptions::default()
                }
            )
            .await
            .is_err()
    );
    backend.close().await?;
    backend.close().await?;
    assert!(
        backend
            .join_as_bot(&room, "bot", ConferenceGrants::observer())
            .await
            .is_err()
    );
    Ok(())
}

#[test]
fn invalid_connection_settings_are_rejected() {
    for url in [
        "https://example.org",
        "ws://example.org?secret",
        "ws://user@example.org",
        "ws://example.org#key",
    ] {
        assert!(
            LiveKitConferenceBackend::new(LiveKitConfig {
                url: Some(url.into()),
                ..settings()
            })
            .is_err()
        );
    }
    for config in [
        LiveKitConfig {
            audio_channels: 0,
            ..settings()
        },
        LiveKitConfig {
            audio_sample_rate: 1,
            ..settings()
        },
        LiveKitConfig {
            publish_queue_ms: 0,
            ..settings()
        },
        LiveKitConfig {
            access_ttl: Duration::ZERO,
            ..settings()
        },
    ] {
        assert!(LiveKitConferenceBackend::new(config).is_err());
    }
}

#[tokio::test]
async fn service_uses_the_publishers_identity_and_rejects_a_stale_eviction()
-> Result<(), ChannelError> {
    use axum::{Router, body::Bytes, routing::post};
    use livekit_protocol::{ListParticipantsResponse, MuteRoomTrackRequest};
    use prost::Message;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let config = LiveKitConfig {
        url: Some(format!("ws://{}", listener.local_addr()?)),
        remote_unmute: true,
        ..settings()
    };
    let backend = LiveKitConferenceBackend::new(config)?;
    let info = ParticipantInfo {
        identity: "speaker".into(),
        sid: "live".into(),
        tracks: vec![TrackInfo {
            sid: "microphone".into(),
            ..TrackInfo::default()
        }],
        ..ParticipantInfo::default()
    };
    let roster = ListParticipantsResponse {
        participants: vec![info],
    }
    .encode_to_vec();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let app = Router::new()
        .route(
            "/twirp/livekit.RoomService/ListParticipants",
            post(move || async move { roster }),
        )
        .route(
            "/twirp/livekit.RoomService/MutePublishedTrack",
            post(move |body: Bytes| {
                drop(tx.send(body));
                async {}
            }),
        );
    let task = tokio::spawn(async move { axum::serve(listener, app).await });
    let room = RoomId::new("room")?;
    backend.mute_track(&room, "microphone").await?;
    backend.unmute_track(&room, "microphone").await?;
    for expected in [true, false] {
        let request = MuteRoomTrackRequest::decode(rx.try_recv()?)?;
        assert_eq!(request.room, "room");
        assert_eq!(request.identity, "speaker");
        assert_eq!(request.track_sid, "microphone");
        assert_eq!(request.muted, expected);
    }
    assert!(backend.mute_track(&room, "unknown").await.is_err());
    let stale = BotSession::new("old".into(), room.clone(), "speaker".into());
    backend.server.evict(&stale).await?;
    // An ordinary HTTP 404 is not a Twirp confirmation of departure.
    assert!(
        backend
            .remove_participant(&room, &ParticipantId::new("speaker")?)
            .await
            .is_err()
    );
    backend.close().await?;
    task.abort();
    Ok(())
}

#[test]
fn refresh_must_keep_the_original_identity_and_room() -> Result<(), ChannelError> {
    let service = Server::new(settings())?;
    let room = RoomId::new("meeting")?;
    let bot = BotSession::new("session".into(), room.clone(), "bot".into());
    for (target, id, allowed) in [
        ("meeting", "bot", true),
        ("destination", "bot", false),
        ("meeting", "guest", false),
    ] {
        let signed = service.access(
            &RoomId::new(target)?,
            id,
            ConferenceGrants::observer(),
            BackendMintAccessOptions::default(),
            false,
        )?;
        assert_eq!(service.matches_room(&bot, &signed.token), allowed);
    }
    assert!(!service.matches_room(&bot, ""));
    Ok(())
}

#[test]
fn the_native_queue_size_fits_at_the_highest_stereo_rate() {
    let valid = |publish_queue_ms| {
        Server::new(LiveKitConfig {
            publish_queue_ms,
            ..settings()
        })
        .is_ok()
    };
    assert!(valid(44_730));
    assert!(!valid(44_731));
    assert!(!valid(60_000));
}

#[tokio::test]
async fn an_observer_cannot_replace_the_channels_departure_handler() -> Result<(), ChannelError> {
    let backend = LiveKitConferenceBackend::new(settings())?;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    for listener in [1, 2] {
        let tx = tx.clone();
        backend.on_bot_session_ended(Arc::new(move |_, _| {
            let tx = tx.clone();
            Box::pin(async move {
                tx.send(listener)?;
                if listener == 1 {
                    return Err("first handler failed".into());
                }
                Ok(())
            })
        }));
    }
    let bot = BotSession::new("sid".into(), RoomId::new("room")?, "bot".into());
    backend
        .callbacks
        .on_bot_session_ended
        .notify(|cb| cb(bot.clone(), "lost".into()))
        .await;
    assert_eq!(rx.try_recv()?, 1);
    assert_eq!(rx.try_recv()?, 2);
    Ok(())
}

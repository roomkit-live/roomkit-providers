//! A loopback room service for the default admission example.
use axum::{
    Router,
    body::Bytes,
    http::{HeaderMap, StatusCode},
    routing::post,
};
use livekit_protocol::CreateRoomRequest;
use livekit_token::TokenVerifier;
use prost::Message;
use roomkit::{
    ChannelError, ConferenceBackend, ConferenceGrants,
    conference::{BackendMintAccessOptions, EnsureRoomOptions},
    model::{ParticipantId, RoomId},
};
use roomkit_providers_livekit::{LiveKitConferenceBackend, LiveKitConfig};
use std::sync::Arc;
use tokio::net::TcpListener;
use uuid::Uuid;

pub(super) async fn check() -> Result<(), ChannelError> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let key = Uuid::new_v4().simple().to_string();
    let secret = Uuid::new_v4().simple().to_string();
    let verifier = Arc::new(TokenVerifier::with_api_key(&key, &secret));
    let backend = LiveKitConferenceBackend::new(LiveKitConfig {
        url: Some(format!("ws://{}", listener.local_addr()?)),
        api_key: Some(key),
        api_secret: Some(secret),
        ..LiveKitConfig::default()
    })?;
    let service = room_service(Arc::clone(&verifier));
    let task = tokio::spawn(async move { axum::serve(listener, service).await });
    let room = RoomId::new("meeting")?;
    backend
        .ensure_room(&room, EnsureRoomOptions::default())
        .await?;
    let guest = ParticipantId::new("listener")?;
    let access = backend
        .mint_access(
            &room,
            &guest,
            ConferenceGrants {
                publish_audio: false,
                publish_video: false,
                publish_screen_share: false,
                ..ConferenceGrants::default()
            },
            BackendMintAccessOptions::default(),
        )
        .await?;
    let claims = verifier.verify(&access.token)?;
    if claims.sub != guest.as_str()
        || claims.video.room != room.as_str()
        || !claims.video.room_join
        || claims.video.can_publish()
        || !claims.video.can_subscribe()
        || claims.video.room_admin
    {
        return Err("Incorrect listening grant".into());
    }
    backend.close().await?;
    task.abort();
    Ok(())
}

fn room_service(verifier: Arc<TokenVerifier>) -> Router {
    Router::new().route(
        "/twirp/livekit.RoomService/CreateRoom",
        post(move |headers: HeaderMap, body: Bytes| {
            let verifier = Arc::clone(&verifier);
            async move {
                let valid = headers
                    .get("authorization")
                    .and_then(|h| h.to_str().ok())
                    .and_then(|s| s.strip_prefix("Bearer "))
                    .and_then(|jwt| verifier.verify(jwt).ok())
                    .is_some_and(|c| c.video.room_create && !c.video.room_admin);
                if valid && CreateRoomRequest::decode(body).is_ok_and(|r| r.name == "meeting") {
                    StatusCode::OK
                } else {
                    StatusCode::FORBIDDEN
                }
            }
        }),
    )
}

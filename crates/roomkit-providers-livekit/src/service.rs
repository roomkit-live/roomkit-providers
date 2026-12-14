//! `RoomService` requests use `LiveKit`'s protobuf definitions and scoped server tokens.
use super::{config::Server, mapping};
use livekit_protocol as proto;
use livekit_token::VideoGrants;
use prost::Message;
use roomkit::{
    ChannelError, ConferenceGrants, ConferenceParticipant, RoomKitError,
    conference::EnsureRoomOptions, model::RoomId,
};
use std::time::Duration;

fn admin(room: &RoomId) -> VideoGrants {
    VideoGrants {
        room: room.to_string(),
        room_admin: true,
        ..Default::default()
    }
}

impl Server {
    async fn http(&self) -> Result<reqwest::Client, ChannelError> {
        let mut cached = self.client.lock().await;
        if let Some(client) = cached.as_ref() {
            return Ok(client.clone());
        }
        let tls = tokio::task::spawn_blocking(roomkit_providers_http::tls_config).await??;
        let mut client = reqwest::Client::builder()
            .tls_backend_preconfigured(tls)
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none());
        if matches!(
            url::Url::parse(&self.url)?.host_str(),
            Some("localhost" | "127.0.0.1" | "[::1]")
        ) {
            client = client.no_proxy();
        }
        let client = client.build()?;
        *cached = Some(client.clone());
        Ok(client)
    }

    async fn call(
        &self,
        method: &'static str,
        grants: VideoGrants,
        request: impl Message,
    ) -> Result<Vec<u8>, ChannelError> {
        let token = self
            .signer()
            .with_grants(grants)
            .with_ttl(Duration::from_secs(60))
            .to_jwt()
            .map_err(|_| "LiveKit service token signing failed")?;
        let base = url::Url::parse(&self.url)?
            .as_str()
            .trim_end_matches('/')
            .replacen("ws", "http", 1);
        let mut reply = self
            .http()
            .await?
            .post(format!("{base}/twirp/livekit.RoomService/{method}"))
            .bearer_auth(token)
            .header("Content-Type", "application/protobuf")
            .body(request.encode_to_vec())
            .send()
            .await
            .map_err(reqwest::Error::without_url)?;
        let status = reply.status();
        let mut body = Vec::new();
        while let Some(next) = reply.chunk().await.map_err(reqwest::Error::without_url)? {
            if body.len().saturating_add(next.len()) > 8 * 1024 * 1024 {
                return Err("LiveKit service response exceeds 8 MiB".into());
            }
            body.extend_from_slice(&next);
        }
        if status == reqwest::StatusCode::NOT_FOUND
            && method == "RemoveParticipant"
            && serde_json::from_slice::<serde_json::Value>(&body).is_ok_and(|v| {
                v.get("code").and_then(serde_json::Value::as_str) == Some("not_found")
            })
        {
            return Ok(Vec::new());
        }
        if !status.is_success() {
            return Err(format!("LiveKit {method} failed with HTTP {}", status.as_u16()).into());
        }
        Ok(body)
    }

    pub(super) async fn ensure(
        &self,
        room: &RoomId,
        options: EnsureRoomOptions,
    ) -> Result<(), ChannelError> {
        if options.e2ee {
            return Err(RoomKitError::ConferenceCapability(
                "LiveKit bot key exchange unavailable".into(),
            )
            .into());
        }
        let mut request = proto::CreateRoomRequest {
            name: room.to_string(),
            ..Default::default()
        };
        if let Some(meta) = options.metadata.filter(|m| !m.is_empty()) {
            request.metadata = serde_json::to_string(
                &serde_json::json!({(self.config.room_metadata_key.clone()):meta}),
            )?;
        }
        self.call(
            "CreateRoom",
            VideoGrants {
                room_create: true,
                ..Default::default()
            },
            request,
        )
        .await?;
        Ok(())
    }

    pub(super) async fn delete(&self, room: &RoomId) -> Result<(), ChannelError> {
        self.call(
            "DeleteRoom",
            VideoGrants {
                room_create: true,
                ..Default::default()
            },
            proto::DeleteRoomRequest {
                room: room.to_string(),
            },
        )
        .await?;
        Ok(())
    }

    pub(super) async fn list(
        &self,
        room: &RoomId,
    ) -> Result<Vec<ConferenceParticipant>, ChannelError> {
        let bytes = self
            .call(
                "ListParticipants",
                admin(room),
                proto::ListParticipantsRequest {
                    room: room.to_string(),
                },
            )
            .await?;
        proto::ListParticipantsResponse::decode(bytes.as_slice())?
            .participants
            .into_iter()
            .map(|p| mapping::participant(room, p))
            .collect()
    }

    pub(super) async fn remove(&self, room: &RoomId, identity: String) -> Result<(), ChannelError> {
        self.call(
            "RemoveParticipant",
            admin(room),
            proto::RoomParticipantIdentity {
                room: room.to_string(),
                identity,
                ..Default::default()
            },
        )
        .await?;
        Ok(())
    }

    // The service removes by identity. A successor with a new SID must stay.
    pub(super) async fn evict(&self, bot: &roomkit::BotSession) -> Result<(), ChannelError> {
        let roster = self.list(&bot.room_id).await?;
        if roster.iter().any(|p| {
            p.participant_id.as_str() == bot.identity
                && p.metadata
                    .get("livekit.sid")
                    .and_then(serde_json::Value::as_str)
                    == Some(&bot.id)
        }) {
            self.remove(&bot.room_id, bot.identity.clone()).await?;
        }
        Ok(())
    }

    pub(super) async fn update(
        &self,
        room: &RoomId,
        identity: &str,
        grants: ConferenceGrants,
    ) -> Result<(), ChannelError> {
        self.call(
            "UpdateParticipant",
            admin(room),
            proto::UpdateParticipantRequest {
                room: room.to_string(),
                identity: identity.into(),
                permission: Some(mapping::permission(grants)),
                ..Default::default()
            },
        )
        .await?;
        Ok(())
    }

    pub(super) async fn mute(
        &self,
        room: &RoomId,
        track: &str,
        muted: bool,
    ) -> Result<(), ChannelError> {
        if !muted && !self.config.remote_unmute {
            return Err(
                RoomKitError::ConferenceCapability("Remote unmute is disabled".into()).into(),
            );
        }
        let publisher = self
            .list(room)
            .await?
            .into_iter()
            .find(|p| p.tracks.iter().any(|t| t.id == track))
            .ok_or("No participant publishes that track")?;
        self.call(
            "MutePublishedTrack",
            admin(room),
            proto::MuteRoomTrackRequest {
                room: room.to_string(),
                identity: publisher.participant_id.to_string(),
                track_sid: track.into(),
                muted,
            },
        )
        .await?;
        Ok(())
    }
}

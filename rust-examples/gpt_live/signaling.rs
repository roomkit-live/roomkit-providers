//! Loopback signaling. Each call owns its ICE candidates and RoomKit session.
use super::call::{self, ProviderConfig};
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode, header},
};
use roomkit::{ChannelError, model::ParticipantId};
use roomkit_providers_webrtc::{
    RTCIceCandidateInit, WebRtcConfig, WebRtcConnection, WebRtcVoiceBackend,
};
use roomkit_realtime::StartSessionOptions;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError, Weak},
};

type Calls = Arc<Mutex<HashMap<String, Entry>>>;
struct Entry {
    bearer: String,
    peer: Weak<WebRtcConnection>,
}
#[derive(Clone, Default)]
pub(super) struct Signaling(Calls);
struct Reservation {
    calls: Calls,
    id: String,
}
impl Drop for Reservation {
    fn drop(&mut self) {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.id);
    }
}

#[derive(Deserialize)]
pub(super) struct Signal {
    webrtc_id: String,
    #[serde(flatten)]
    body: Body,
}
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
enum Body {
    Offer { sdp: String },
    IceCandidate { candidate: RTCIceCandidateInit },
    Hangup,
}

impl Signaling {
    fn reserve(&self, id: &str, bearer: &str) -> Result<Reservation, StatusCode> {
        let mut calls = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if calls.contains_key(id) {
            return Err(StatusCode::CONFLICT);
        }
        if calls.len() >= 8 {
            return Err(StatusCode::TOO_MANY_REQUESTS);
        }
        calls.insert(
            id.into(),
            Entry {
                bearer: bearer.into(),
                peer: Weak::new(),
            },
        );
        Ok(Reservation {
            calls: Arc::clone(&self.0),
            id: id.into(),
        })
    }
    fn owner(&self, id: &str, bearer: &str) -> Result<Arc<WebRtcConnection>, StatusCode> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(id)
            .filter(|entry| entry.bearer == bearer)
            .and_then(|entry| entry.peer.upgrade())
            .ok_or(StatusCode::NOT_FOUND)
    }
}

pub(super) async fn handle(
    State(site): State<super::server::Site>,
    headers: HeaderMap,
    Json(signal): Json<Signal>,
) -> Result<Json<Value>, StatusCode> {
    if headers.get(header::ORIGIN).and_then(|v| v.to_str().ok())
        != Some(&format!("http://{}", site.authority))
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or(StatusCode::UNAUTHORIZED)?;
    if signal.webrtc_id.is_empty() || signal.webrtc_id.len() > 128 {
        return Err(StatusCode::BAD_REQUEST);
    }
    match signal.body {
        Body::Offer { sdp } => {
            let reservation = site.signals.reserve(&signal.webrtc_id, bearer)?;
            let options = WebRtcConfig {
                bind_address: ([127, 0, 0, 1], 0).into(),
                ..Default::default()
            };
            let (peer, answer) = WebRtcConnection::answer(sdp, options)
                .await
                .map_err(|_| StatusCode::BAD_REQUEST)?;
            if let Some(entry) = site
                .signals
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get_mut(&signal.webrtc_id)
            {
                entry.peer = Arc::downgrade(&peer);
            }
            tokio::spawn(async move {
                let _reservation = reservation;
                if conversation(site.config, Arc::clone(&peer)).await.is_err() {
                    eprintln!("WebRTC conversation ended with an error.");
                }
                peer.close().await;
            });
            Ok(Json(json!({"type":"answer", "sdp":answer})))
        }
        Body::IceCandidate { candidate } => {
            site.signals
                .owner(&signal.webrtc_id, bearer)?
                .add_ice_candidate(candidate)
                .await
                .map_err(|_| StatusCode::BAD_REQUEST)?;
            Ok(Json(json!({"status":"success"})))
        }
        Body::Hangup => {
            // The SCTP close may already have released this call.
            if let Ok(peer) = site.signals.owner(&signal.webrtc_id, bearer) {
                peer.close().await;
            }
            Ok(Json(json!({"status":"success"})))
        }
    }
}

async fn conversation(
    config: ProviderConfig,
    peer: Arc<WebRtcConnection>,
) -> Result<(), ChannelError> {
    let (kit, channel, room) = call::room(
        config,
        Arc::new(WebRtcVoiceBackend::default()),
        roomkit_realtime::RealtimeVoiceChannelOptions::default(),
    )
    .await?;
    let outcome = tokio::select! {
        session = channel.start_session(room, ParticipantId::new("listener")?, Arc::clone(&peer), StartSessionOptions::default()) => Some(session),
        () = peer.closed() => None,
    };
    if let Some(Ok(session)) = &outcome {
        peer.closed().await;
        channel.end_session(session).await;
    }
    channel.close().await;
    kit.close().await?;
    outcome.transpose().map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pending_ids_are_exclusive_bounded_and_released_on_cancellation() -> Result<(), StatusCode> {
        let signals = Signaling::default();
        let reservations = (0..8)
            .map(|i| signals.reserve(&i.to_string(), "owner"))
            .collect::<Result<Vec<_>, _>>()?;
        assert!(matches!(
            signals.reserve("0", "other"),
            Err(StatusCode::CONFLICT)
        ));
        assert!(matches!(
            signals.reserve("extra", "owner"),
            Err(StatusCode::TOO_MANY_REQUESTS)
        ));
        assert!(matches!(
            signals.owner("0", "other"),
            Err(StatusCode::NOT_FOUND)
        ));
        drop(reservations);
        signals.reserve("0", "next")?;
        Ok(())
    }
}

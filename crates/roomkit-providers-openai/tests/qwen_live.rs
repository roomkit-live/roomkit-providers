//! Qwen Audio Live duplex wire protocol.
#![cfg(feature = "live")]
#![expect(
    clippy::unwrap_used,
    reason = "The script pins each successful handshake and callback."
)]
use roomkit::{
    model::{ChannelId, ParticipantId, RoomId},
    voice::{VoiceSession, VoiceSessionOptions},
};
use roomkit_providers_client::harness::websocket::{Frame, WebSocketPeer};
use roomkit_providers_openai::live::{QwenLiveConfig, QwenLiveProvider};
use roomkit_realtime::{ConnectOptions, RealtimeVoiceProvider};
use serde_json::json;
use std::{sync::Arc, time::Duration};
use tokio::{sync::mpsc, time::timeout};

const KEY: &str = "test-only-private-key";

fn session() -> Arc<VoiceSession> {
    Arc::new(VoiceSession::new(
        "test".into(),
        RoomId::new("room").unwrap(),
        ParticipantId::new("user").unwrap(),
        ChannelId::new("voice").unwrap(),
        VoiceSessionOptions::default(),
    ))
}

#[tokio::test]
async fn qwen_separates_speaker_turns_and_receives_usage_at_hangup() {
    let peer = WebSocketPeer::serving(vec![
        Frame::Client(json!({"type":"session.update","event_id":"0","session":{
            "model":"qwen-audio-4.0-realtime-preview",
            "turn_detection":{"type":"duplex"},"modalities":["text","audio"],
            "delegation":{"type":"responses","responses":{"model":"qwen4-max"}}
        }})),
        Frame::Server(json!({"type":"session.created","session":{"id":"remote"}})),
        Frame::Server(json!({"type":"session.usage.updated","usage":{"seconds":1}})),
        Frame::Server(json!({"type":"session.updated"})),
        Frame::Client(json!({"type":"session.input_audio.append","audio":"AAE=","event_id":"1"})),
        Frame::Server(json!({"type":"session.input_transcript.delta","delta":"one"})),
        Frame::Server(json!({"type":"session.output_transcript.delta","delta":"reply"})),
        Frame::Server(json!({"type":"session.input_transcript.delta","delta":" two"})),
        Frame::Client(json!({"type":"session.close","event_id":"2"})),
        Frame::Server(json!({"type":"session.closed","usage":{"seconds":7}})),
        Frame::ClientClose(None),
    ])
    .await;
    let mut config = QwenLiveConfig::new(KEY);
    config.base_url = Some(peer.url().clone());
    config.turn_gap = Duration::from_millis(150);
    let p = QwenLiveProvider::new(config).unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    p.on_transcription(Arc::new(move |_, text, role, done| {
        if done {
            tx.send((json!(role), text)).unwrap();
        }
        Box::pin(async { Ok(()) })
    }));
    let s = session();
    p.connect(
        Arc::clone(&s),
        &ConnectOptions {
            input_sample_rate: 16000,
            output_sample_rate: 24000,
            server_vad: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(s.last_usage().get("live_seconds"), Some(&json!(1)));
    p.send_audio(&s, vec![0, 1].into()).await.unwrap();
    let mut results = Vec::new();
    for _ in 0..2 {
        results.push(
            timeout(Duration::from_secs(3), rx.recv())
                .await
                .unwrap()
                .unwrap(),
        );
    }
    assert!(results.contains(&(json!("user"), "one two".into())));
    assert!(results.contains(&(json!("assistant"), "reply".into())));
    p.disconnect(&s).await.unwrap();
    assert_eq!(s.last_usage().get("live_seconds"), Some(&json!(7)));
    peer.finish().await.unwrap();
}

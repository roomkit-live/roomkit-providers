//! An event the application reports reaches the OpenAI Realtime model as a
//! system message (RFC §12.4): its wire has no place for information apart
//! from an instruction, and the event's marking says what it is.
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
use roomkit_providers_openai::realtime::{OpenAIRealtimeProvider, OpenAiRealtimeConfig};
use roomkit_realtime::{ConnectOptions, EVENT_INTENT, InjectTextOptions, RealtimeVoiceProvider};
use serde_json::json;
use std::sync::Arc;

fn session() -> Arc<VoiceSession> {
    Arc::new(VoiceSession::new(
        "test".into(),
        RoomId::new("room").unwrap(),
        ParticipantId::new("user").unwrap(),
        ChannelId::new("voice").unwrap(),
        VoiceSessionOptions::default(),
    ))
}

fn system(text: &str) -> Frame {
    Frame::Client(json!({"type":"conversation.item.create","item":{
        "type":"message","role":"system","content":[{"type":"input_text","text":text}]
    }}))
}

#[tokio::test]
async fn a_reported_event_is_a_system_message_answered_unless_silent() {
    let pcm = json!({"type":"audio/pcm","rate":24000});
    let peer = WebSocketPeer::serving(vec![
        Frame::Server(json!({"type":"session.created","session":{"id":"remote"}})),
        Frame::Client(
            json!({"type":"session.update","session":{"type":"realtime","output_modalities":["audio"],"audio":{
                "input":{"format":pcm,"transcription":{"model":"gpt-4o-transcribe"},"noise_reduction":{"type":"far_field"},"turn_detection":null},"output":{"format":pcm}
            }}}),
        ),
        Frame::Server(json!({"type":"session.updated","session":{"id":"updated"}})),
        system("Marc wrote to you."),
        Frame::Client(json!({"type":"response.create"})),
        system("Spotify was updated."),
        Frame::ClientClose(None),
    ])
    .await;
    let mut config = OpenAiRealtimeConfig::new("offline");
    peer.url().clone_into(&mut config.base_url);
    let provider = OpenAIRealtimeProvider::new(config).unwrap();
    assert_eq!(provider.event_role(), "system");
    let s = session();
    let options = ConnectOptions {
        input_sample_rate: 24000,
        server_vad: false,
        ..Default::default()
    };
    provider.connect(Arc::clone(&s), &options).await.unwrap();
    assert_eq!(
        s.provider_session_id.lock().unwrap().as_deref(),
        Some("updated")
    );
    for (text, silent) in [
        ("Marc wrote to you.", false),
        ("Spotify was updated.", true),
    ] {
        let event = InjectTextOptions {
            role: EVENT_INTENT.into(),
            silent,
        };
        provider.inject_text(&s, text, &event).await.unwrap();
    }
    provider.disconnect(&s).await.unwrap();
    peer.finish().await.unwrap();
}

//! OpenAI Realtime system events, session updates and provider errors.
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

fn system(text: &str) -> Frame {
    Frame::Client(json!({"type":"conversation.item.create","item":{
        "type":"message","role":"system","content":[{"type":"input_text","text":text}]
    }}))
}

async fn setup(tail: Vec<Frame>) -> (WebSocketPeer, OpenAIRealtimeProvider, ConnectOptions) {
    let pcm = json!({"type":"audio/pcm","rate":24000});
    let mut frames = vec![
        Frame::Server(json!({"type":"session.created","session":{"id":"remote"}})),
        Frame::Client(
            json!({"type":"session.update","session":{"type":"realtime","output_modalities":["audio"],"audio":{
                "input":{"format":pcm,"transcription":{"model":"gpt-4o-transcribe"},"noise_reduction":{"type":"far_field"},"turn_detection":null},"output":{"format":pcm}
            }}}),
        ),
    ];
    frames.extend(tail);
    frames.push(Frame::ClientClose(None));
    let peer = WebSocketPeer::serving(frames).await;
    let mut config = OpenAiRealtimeConfig::new(KEY);
    peer.url().clone_into(&mut config.base_url);
    let provider = OpenAIRealtimeProvider::new(config).unwrap();
    let options = ConnectOptions {
        input_sample_rate: 24000,
        server_vad: false,
        ..Default::default()
    };
    (peer, provider, options)
}

#[tokio::test]
async fn a_reported_event_is_a_system_message_answered_unless_silent() {
    let (peer, provider, options) = setup(vec![
        Frame::Server(json!({"type":"session.updated","session":{"id":"updated"}})),
        system("Marc wrote to you."),
        Frame::Client(json!({"type":"response.create"})),
        system("Spotify was updated."),
    ])
    .await;
    assert_eq!(provider.event_role(), "system");
    let s = session();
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

fn rejected() -> Frame {
    Frame::Server(
        json!({"type":"error","error":{"code":format!("invalid_{KEY}"),"message":format!("Rejected {KEY}")}}),
    )
}

#[tokio::test]
async fn a_rejected_session_does_not_echo_the_key() {
    let (peer, provider, options) = setup(vec![rejected()]).await;
    let failure = provider
        .connect(session(), &options)
        .await
        .unwrap_err()
        .to_string();
    assert!(failure.contains("Rejected") && !failure.contains(KEY));
    peer.finish().await.unwrap();
}

#[tokio::test]
async fn error_and_failed_response_callbacks_do_not_echo_the_key() {
    let (peer, provider, options) = setup(vec![
        Frame::Server(json!({"type":"session.updated"})),
        rejected(),
        Frame::Server(
            json!({"type":"response.done","response":{"status":"failed","status_details":{
                "error":{"type":format!("invalid_{KEY}"),"message":format!("Rejected {KEY}")}
            }}}),
        ),
    ])
    .await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    provider.on_error(Arc::new(move |_, code, message| {
        tx.send((code, message)).unwrap();
    }));
    let s = session();
    provider.connect(Arc::clone(&s), &options).await.unwrap();
    for _ in 0..2 {
        let (code, message) = timeout(Duration::from_secs(3), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(code.contains("invalid") && !code.contains(KEY));
        assert!(message.contains("Rejected") && !message.contains(KEY));
    }
    provider.disconnect(&s).await.unwrap();
    peer.finish().await.unwrap();
}

#[tokio::test]
async fn grok_keeps_search_and_finishes_each_input_transcript_once() {
    use roomkit_providers_openai::realtime::{XAIRealtimeProvider, XaiRealtimeConfig};
    let snapshot = |id: &str, text: &str| {
        Frame::Server(json!({
            "type":"conversation.item.input_audio_transcription.completed","item_id":id,"transcript":text
        }))
    };
    let peer = WebSocketPeer::serving(vec![
        Frame::Client(json!({"type":"session.update","session":{
            "voice":"eve","input_audio_transcription":{"model":"grok-2-audio"},
            "audio":{"input":{"format":{"type":"audio/pcm","rate":16000}},
                     "output":{"format":{"type":"audio/pcm","rate":24000}}},
            "modalities":["text","audio"],"tools":[{"type":"x_search"}],
            "turn_detection":{"type":"server_vad"}
        }})),
        Frame::Server(json!({"type":"session.updated","session":{"id":"remote"}})),
        snapshot("one", "A"),
        snapshot("one", "A"),
        snapshot("one", "A voice"),
        snapshot("one", "Two voices"),
        snapshot("two", "B"),
        Frame::Server(json!({"type":"response.created"})),
        snapshot("three", "Last"),
        Frame::ClientClose(None),
    ])
    .await;
    let mut config = XaiRealtimeConfig::new(KEY);
    peer.url().clone_into(&mut config.base_url);
    let p = XAIRealtimeProvider::new(config).unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    p.on_transcription(Arc::new(move |_, text, _, done| {
        tx.send((text, done)).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let s = session();
    p.connect(
        Arc::clone(&s),
        &ConnectOptions {
            input_sample_rate: 16000,
            output_sample_rate: 24000,
            server_vad: true,
            tools: Some(vec![json!({"type":"x_search"})]),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    for (text, done) in [
        ("A", false),
        (" voice", false),
        ("Two voices", false),
        ("Two voices", true),
        ("B", false),
        ("B", true),
        ("Last", false),
    ] {
        assert_eq!(
            timeout(Duration::from_secs(3), rx.recv()).await.unwrap(),
            Some((text.to_owned(), done))
        );
    }
    p.disconnect(&s).await.unwrap();
    assert_eq!(rx.try_recv().unwrap(), ("Last".to_owned(), true));
    peer.finish().await.unwrap();
}

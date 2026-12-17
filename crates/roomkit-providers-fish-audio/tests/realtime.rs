//! Exercise the public provider over a loopback WebSocket.
#![expect(
    clippy::unwrap_used,
    reason = "A missing frame or a rejected handshake fails the test."
)]

use base64::{Engine, engine::general_purpose::STANDARD};
use roomkit::{
    model::{ChannelId, ParticipantId, RoomId},
    voice::{VoiceSession, VoiceSessionOptions, VoiceSessionState},
};
use roomkit_providers_client::harness::websocket::{
    Frame::{self, Client, ClientClose, Server},
    WebSocketPeer,
};
use roomkit_providers_fish_audio::{FishAudioRealtimeConfig, FishAudioRealtimeProvider};
use roomkit_realtime::{
    ConnectOptions, InjectTextOptions, RealtimeToolArguments, RealtimeVoiceProvider,
    ReconfigureOptions, TranscriptionRole,
};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::{sync::mpsc, time::timeout};

const KEY: &str = "test-only-secret-key";

fn provider(url: String) -> FishAudioRealtimeProvider {
    let mut conf = FishAudioRealtimeConfig::new(KEY);
    conf.base_url = url;
    let provider = FishAudioRealtimeProvider::new(conf).unwrap();
    assert!(!format!("{provider:?}").contains(KEY));
    provider
}

fn session() -> Arc<VoiceSession> {
    Arc::new(VoiceSession::new(
        "call".into(),
        RoomId::new("room").unwrap(),
        ParticipantId::new("caller").unwrap(),
        ChannelId::new("voice").unwrap(),
        VoiceSessionOptions::default(),
    ))
}

fn update(vad: bool) -> Value {
    let detection = vad.then(||json!({"type":"semantic_vad","eagerness":"auto","create_response":true,"interrupt_response":true}));
    json!({"type":"session.update","session":{"type":"realtime","output_modalities":["audio"],"audio":{
        "input":{"format":{"type":"audio/pcm","rate":16000},"turn_detection":detection,"transcription":{}},
        "output":{"format":{"type":"audio/pcm","rate":24000}}
    }}})
}

async fn script(setup: Value, tail: Vec<Frame>) -> WebSocketPeer {
    let mut frames = vec![
        Server(json!({"type":"session.created","session":{"id":"s1"}})),
        Client(setup),
        Server(json!({"type":"session.updated"})),
    ];
    frames.extend(tail);
    frames.push(ClientClose(None));
    WebSocketPeer::serving(frames).await
}

async fn next<T>(rx: &mut mpsc::UnboundedReceiver<T>) -> T {
    timeout(Duration::from_secs(4), rx.recv())
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn invalid_settings_fail_before_dial() {
    for url in [
        "ws://example.com",
        "wss://example.com/?model=x",
        "https://api.fish.audio",
    ] {
        let mut c = FishAudioRealtimeConfig::new(KEY);
        c.base_url = url.into();
        assert!(FishAudioRealtimeProvider::new(c).is_err());
    }
    assert!(FishAudioRealtimeProvider::new(FishAudioRealtimeConfig::new(" ")).is_err());
    let p = provider("ws://127.0.0.1:1".into());
    assert!(!p.full_duplex() && p.supports_tools() && p.supports_mid_session_reconfigure());
    assert_eq!(p.model_name(), "realtime-1-mini");
    for o in [
        ConnectOptions {
            input_sample_rate: 7999,
            ..Default::default()
        },
        ConnectOptions {
            output_sample_rate: 48001,
            ..Default::default()
        },
        ConnectOptions {
            voice: Some("marin".into()),
            ..Default::default()
        },
        ConnectOptions {
            tools: Some(vec![json!({"type":"web_search"})]),
            ..Default::default()
        },
        ConnectOptions {
            provider_config: Some([("audio_lead_ms".into(), json!(501))].into_iter().collect()),
            ..Default::default()
        },
    ] {
        let s = session();
        assert!(p.connect(Arc::clone(&s), &o).await.is_err());
        assert_eq!(s.state(), VoiceSessionState::Connecting);
    }
}

#[tokio::test]
async fn audio_transcripts_interruption_and_usage() {
    let peer=script(update(true),vec![
        Client(json!({"type":"input_audio_buffer.append","audio":STANDARD.encode([0;640])})),
        Server(json!({"type":"input_audio_buffer.speech_started"})),
        Server(json!({"type":"input_audio_buffer.speech_stopped"})),
        Server(json!({"type":"response.created"})),
        Server(json!({"type":"response.output_audio_transcript.delta","delta":"Scheduled"})),
        Server(json!({"type":"conversation.item.input_audio_transcription.completed","transcript":"Question"})),
        Server(json!({"type":"response.output_audio.delta","delta":"AQACAA=="})),
        Server(json!({"type":"input_audio_buffer.speech_started"})),
        Server(json!({"type":"response.output_audio_transcript.done","transcript":"Scheduled but never heard"})),
        Server(json!({"type":"response.done","response":{"status":"cancelled","usage":{"input_tokens":22,"output_tokens":9,"total_tokens":31}}})),
    ]).await;
    let p = provider(peer.url());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let speak = tx.clone();
    p.on_speech_start(Arc::new(move |_| {
        speak.send(json!("start")).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let audio = tx.clone();
    p.on_audio(Arc::new(move |_, b| {
        audio.send(json!(b.as_ref())).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let words = tx.clone();
    p.on_transcription(Arc::new(move |_, t, role, done| {
        words.send(json!([role, t, done])).unwrap();
        Box::pin(async { Ok(()) })
    }));
    p.on_response_end(Arc::new(move |_| {
        tx.send(json!("end")).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let s = session();
    p.connect(Arc::clone(&s), &ConnectOptions::default())
        .await
        .unwrap();
    assert!(p.send_audio(&s, vec![0].into()).await.is_err());
    p.send_audio(&s, vec![0; 640].into()).await.unwrap();
    for expected in [
        json!("start"),
        json!([TranscriptionRole::Assistant, "Scheduled", false]),
        json!(["user", "Question", true]),
        json!([1, 0, 2, 0]),
        json!("start"),
        json!("end"),
    ] {
        assert_eq!(next(&mut rx).await, expected);
    }
    assert_eq!(s.last_usage().get("total_tokens"), Some(&json!(31)));
    p.close().await.unwrap();
    peer.finish().await.unwrap();
}

#[tokio::test]
async fn parallel_tools_resume_once_on_the_server_and_reconfigure_in_place() {
    let tool = json!({"name":"lookup","description":"Read an order","parameters":{"type":"object","properties":{}}});
    let mut setup = update(true);
    setup.get_mut("session").unwrap().as_object_mut().unwrap().insert("tools".into(),json!([{"type":"function","name":"lookup","description":"Read an order","parameters":{"type":"object","properties":{}}}]));
    let call = |id: &str, args: &str| {
        Server(
            json!({"type":"response.output_item.done","item":{"type":"function_call","name":"lookup","call_id":id,"status":"completed","arguments":args}}),
        )
    };
    let output = |id: &str| {
        Client(
            json!({"type":"conversation.item.create","item":{"type":"function_call_output","call_id":id,"output":"ok"}}),
        )
    };
    let peer=script(setup,vec![
        Server(json!({"type":"response.created"})),
        Server(json!({"type":"response.function_call_arguments.done","call_id":"a","name":"lookup","arguments":"{}"})),
        call("a","{}"),call("b","{"),
        Server(json!({"type":"response.done","response":{"status":"completed"}})),
        output("b"),output("a"),
        Client(json!({"type":"session.update","event_id":"rk_update","session":{"type":"realtime","tools":[],"fish":{"language":"fr-CA"}}})),
        Server(json!({"type":"session.updated"})),
        Server(json!({"type":"response.created"})),
        Server(json!({"type":"response.output_audio_transcript.done","transcript":"Ready"})),
        Server(json!({"type":"response.done","response":{"status":"completed"}})),
    ]).await;
    let p = provider(peer.url());
    let (tx, mut calls) = mpsc::unbounded_channel();
    p.on_tool_call(Arc::new(move |_, id, name, args| {
        tx.send((id, name, args)).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let (tx, mut words) = mpsc::unbounded_channel();
    p.on_transcription(Arc::new(move |_, line, _, done| {
        tx.send((line, done)).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let s = session();
    p.connect(
        Arc::clone(&s),
        &ConnectOptions {
            tools: Some(vec![tool]),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        next(&mut calls).await,
        (
            "a".into(),
            "lookup".into(),
            RealtimeToolArguments::Object(serde_json::Map::new())
        )
    );
    assert_eq!(
        next(&mut calls).await,
        (
            "b".into(),
            "lookup".into(),
            RealtimeToolArguments::Text("{".into())
        )
    );
    p.submit_tool_error(&s, "b", "ok").await.unwrap();
    for id in ["a", "a", "unknown"] {
        p.submit_tool_result(&s, id, "ok").await.unwrap();
    }
    p.reconfigure(
        Arc::clone(&s),
        &ReconfigureOptions {
            tools: Some(vec![]),
            provider_config: Some([("language".into(), json!("fr-CA"))].into_iter().collect()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(next(&mut words).await, ("Ready".into(), true));
    p.disconnect(&s).await.unwrap();
    peer.finish().await.unwrap();
}

#[tokio::test]
async fn manual_turn_and_client_cancel() {
    let peer=script(update(false),vec![
        Client(json!({"type":"input_audio_buffer.append","audio":STANDARD.encode([0;3200])})),
        Client(json!({"type":"input_audio_buffer.commit"})),
        Client(json!({"type":"response.create"})),
        Client(json!({"type":"response.cancel"})),
        Client(json!({"type":"conversation.item.create","item":{"type":"message","role":"system","content":[{"type":"input_text","text":"New information"}]}})),
    ]).await;
    let p = provider(peer.url());
    let s = session();
    p.connect(
        Arc::clone(&s),
        &ConnectOptions {
            server_vad: false,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    p.send_audio(&s, vec![0; 3200].into()).await.unwrap();
    p.send_activity_end(&s).await.unwrap();
    p.interrupt(&s).await.unwrap();
    p.inject_text(
        &s,
        "New information",
        &InjectTextOptions {
            role: "event".into(),
            silent: true,
        },
    )
    .await
    .unwrap();
    p.close().await.unwrap();
    peer.finish().await.unwrap();
}

#[tokio::test]
async fn handshake_rejection_redacts_key() {
    let peer=WebSocketPeer::serving(vec![Client(update(true)),
        Server(json!({"type":"error","error":{"code":"no_free_session","message":format!("do not echo {KEY}")}})),
        ClientClose(None)]).await;
    let p = provider(peer.url());
    let error = p
        .connect(session(), &ConnectOptions::default())
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("no_free_session") && !error.contains(KEY));
}

async fn close_during_blocked_tool(queued: usize) {
    use roomkit_providers_client::harness::websocket::Close;

    let mut frames = vec![
        Server(json!({"type":"session.created","session":{"id":"s1"}})),
        Client(update(true)),
        Server(json!({"type":"session.updated"})),
        Server(json!({
            "type": "response.output_item.done",
            "item": {"type": "function_call", "name": "lookup", "call_id": "t",
                     "status": "completed", "arguments": "{}"}
        })),
    ];
    // Fish cancels the unanswered tool on disconnect. The cancellation may
    // have to wait for a slot in the same queue as these audio events.
    for _ in 0..queued {
        frames.push(Server(
            json!({"type":"response.output_audio.delta","delta":"AQACAA=="}),
        ));
    }
    frames.push(Frame::ServerClose(Close {
        code: 1000,
        reason: String::new(),
    }));
    let peer = WebSocketPeer::serving(frames).await;
    let p = provider(peer.url());
    let (entered, mut calls) = mpsc::unbounded_channel();
    p.on_tool_call(Arc::new(move |_, _, _, _| {
        entered.send(()).unwrap();
        Box::pin(std::future::pending())
    }));
    let (errors, mut rx) = mpsc::unbounded_channel();
    p.on_error(Arc::new(move |_, code, _| {
        errors.send(code).unwrap();
    }));
    let s = session();
    p.connect(Arc::clone(&s), &ConnectOptions::default())
        .await
        .unwrap();
    next(&mut calls).await;
    peer.finish().await.unwrap();
    // Only the callback deadline remains. No real socket I/O needs the clock.
    tokio::time::pause();
    let error = timeout(Duration::from_secs(7), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(error, "connection_closed");
    assert_eq!(s.state(), VoiceSessionState::Ended);
    p.close().await.unwrap();
}

#[tokio::test]
async fn remote_close_bounds_a_blocked_tool_with_one_slot_left() {
    close_during_blocked_tool(127).await;
}

#[tokio::test]
async fn remote_close_bounds_a_blocked_tool_with_a_full_queue() {
    close_during_blocked_tool(128).await;
}

//! Exercise the Muse WebSocket contract without network access or credentials.
#![expect(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "A broken local script should fail the test at its first unexpected frame."
)]
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use roomkit::{
    model::{ChannelId, ParticipantId, RoomId},
    voice::{VoiceSession, VoiceSessionOptions, VoiceSessionState},
};
use roomkit_providers_meta::{MetaDelegation, MetaRealtimeConfig, MetaRealtimeProvider};
use roomkit_realtime::{
    ConnectOptions, InjectTextOptions, RealtimeVoiceProvider, TranscriptionRole,
};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::mpsc,
    time::timeout,
};
use tokio_tungstenite::{WebSocketStream, accept_async, tungstenite::Message};

type Peer = WebSocketStream<TcpStream>;
const KEY: &str = "local-test-credential-1234";

fn session() -> Arc<VoiceSession> {
    Arc::new(VoiceSession::new(
        "call".into(),
        RoomId::new("room").unwrap(),
        ParticipantId::new("user").unwrap(),
        ChannelId::new("voice").unwrap(),
        VoiceSessionOptions::default(),
    ))
}
fn options() -> ConnectOptions {
    ConnectOptions {
        input_sample_rate: 24_000,
        voice: Some("cedar".into()),
        ..Default::default()
    }
}
async fn receive(ws: &mut Peer) -> Value {
    let frame = timeout(Duration::from_secs(3), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    serde_json::from_str(frame.to_text().unwrap()).unwrap()
}
async fn next(ws: &mut Peer) -> Value {
    timeout(Duration::from_secs(3), async {
        loop {
            let e = receive(ws).await;
            assert!(e["event_id"].is_string());
            assert_eq!(e["type"], e["message"]["type"]);
            if e["type"] != "input_audio_buffer.append"
                || e["message"]["audio"]
                    .as_str()
                    .is_some_and(|s| !s.bytes().all(|b| b == b'A'))
            {
                return e["message"].clone();
            }
        }
    })
    .await
    .unwrap()
}
async fn emit(ws: &mut Peer, msg: Value) {
    ws.send(Message::text(
        json!({"event_id":"evt","type":msg["type"],"message":msg}).to_string(),
    ))
    .await
    .unwrap();
}
async fn setup(mode: MetaDelegation) -> (MetaRealtimeProvider, TcpListener) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut config = MetaRealtimeConfig::new(KEY);
    config.base_url = format!("ws://{}/v1/voice/realtime", listener.local_addr().unwrap());
    config.delegation = mode;
    (MetaRealtimeProvider::new(config).unwrap(), listener)
}
async fn open(
    p: &MetaRealtimeProvider,
    listener: TcpListener,
    s: &Arc<VoiceSession>,
    o: &ConnectOptions,
) -> (Peer, Value) {
    let server = async {
        let mut ws = accept_async(listener.accept().await.unwrap().0)
            .await
            .unwrap();
        let h = receive(&mut ws).await;
        assert_eq!(h["authorization"]["access_token"], KEY);
        assert_eq!(h["model"], "muse-realtime-voice-1.0");
        assert_eq!(h["session"]["audio"]["output"]["voice"], "cedar");
        assert_eq!(h["session"]["audio"]["input"]["format"]["rate"], 24_000);
        emit(
            &mut ws,
            json!({"type":"session.created","session":{"id":"remote"}}),
        )
        .await;
        (ws, h["session"].clone())
    };
    let (connected, result) = timeout(Duration::from_secs(4), async {
        tokio::join!(p.connect(Arc::clone(s), o), server)
    })
    .await
    .unwrap();
    connected.unwrap();
    assert_eq!(s.state(), VoiceSessionState::Active);
    assert_eq!(
        s.provider_session_id.lock().unwrap().as_deref(),
        Some("remote")
    );
    result
}

#[test]
fn settings_and_catalog() {
    let mut config = MetaRealtimeConfig::new(KEY);
    assert!(!format!("{config:?}").contains(KEY));
    config.endpointing_delay_ms = 450;
    assert!(MetaRealtimeProvider::new(config.clone()).is_err());
    config.endpointing_delay_ms = 400;
    config.web_search = true;
    assert!(MetaRealtimeProvider::new(config.clone()).is_err());
    config.delegation = MetaDelegation::Responses;
    config.base_url = "ws://example.org/".into();
    assert!(MetaRealtimeProvider::new(config).is_err());
    let voices = MetaRealtimeProvider::available_voices();
    assert!(
        voices
            .iter()
            .any(|v| v.id == "cedar" && v.language.as_deref() == Some("fr-FR"))
    );
    assert!(voices.iter().any(|v| v.id == "jade"));
    assert_eq!(
        voices.len(),
        voices
            .iter()
            .map(|v| &v.id)
            .collect::<std::collections::HashSet<_>>()
            .len()
    );
}

#[tokio::test]
async fn handshake_error_never_repeats_the_key() {
    let (p, listener) = setup(MetaDelegation::Disabled).await;
    let s = session();
    let server = async {
        let mut ws = accept_async(listener.accept().await.unwrap().0)
            .await
            .unwrap();
        let _hello = receive(&mut ws).await;
        emit(
            &mut ws,
            json!({"type":"error","error":{"message":format!("denied key {KEY}")}}),
        )
        .await;
    };
    let opts = options();
    let (result, ()) = tokio::join!(p.connect(Arc::clone(&s), &opts), server);
    let reason = result.unwrap_err().to_string();
    assert!(reason.contains("denied"));
    assert!(!reason.contains(KEY));
    assert_eq!(s.state(), VoiceSessionState::Ended);
}

#[tokio::test]
async fn native_vad_drops_interrupted_audio_and_keeps_transcription() {
    let (p, l) = setup(MetaDelegation::Disabled).await;
    let s = session();
    let (tx, mut rx) = mpsc::unbounded_channel();
    p.on_audio(Arc::new(move |_, pcm| {
        tx.send(pcm).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let (tx, mut texts) = mpsc::unbounded_channel();
    p.on_transcription(Arc::new(move |_, text, role, done| {
        tx.send((text, role, done)).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let (mut ws, h) = open(&p, l, &s, &options()).await;
    assert!(h.get("delegation").is_none());
    assert_eq!(
        h["audio"]["input"]["turn_detection"]["vad_settings"]["type"],
        "native_vad"
    );
    p.send_activity_end(&s).await.unwrap();
    p.send_audio(&s, Bytes::from_static(&[1, 0])).await.unwrap();
    assert_eq!(
        next(&mut ws).await,
        json!({"type":"input_audio_buffer.append","audio":"AQA="})
    );
    for msg in [
        json!({"type":"response.created"}),
        json!({"type":"response.output_audio.delta","delta":"AQA="}),
        json!({"type":"input_audio_buffer.speech_started"}),
        json!({"type":"response.output_audio.delta","delta":"AgA="}),
        json!({"type":"response.done","response":{"status":"cancelled"}}),
        json!({"type":"conversation.item.input_audio_transcription.delta","delta":"New"}),
        json!({"type":"conversation.item.input_audio_transcription.completed","transcript":"New"}),
        json!({"type":"future.event"}),
        json!({"type":"response.created"}),
        json!({"type":"response.output_audio.delta","delta":"AwA="}),
    ] {
        emit(&mut ws, msg).await;
    }
    timeout(Duration::from_secs(3), async {
        assert_eq!(rx.recv().await.unwrap().as_ref(), &[1, 0]);
        assert_eq!(rx.recv().await.unwrap().as_ref(), &[3, 0]);
        for done in [false, true] {
            assert_eq!(
                texts.recv().await.unwrap(),
                ("New".to_owned(), TranscriptionRole::User, done)
            );
        }
    })
    .await
    .unwrap();
    assert!(p.is_responding(&s.id));
    p.interrupt(&s).await.unwrap();
    assert_eq!(next(&mut ws).await["type"], "response.cancel");
    p.disconnect(&s).await.unwrap();
}

#[tokio::test]
async fn manual_commit_once_and_quoted_content() {
    let (p, l) = setup(MetaDelegation::Disabled).await;
    let s = session();
    let mut opts = options();
    opts.server_vad = false;
    let (mut ws, h) = open(&p, l, &s, &opts).await;
    assert_eq!(
        h["audio"]["input"]["turn_detection"]["vad_settings"]["type"],
        "manual_endpointing"
    );
    p.send_activity_end(&s).await.unwrap();
    p.send_audio(&s, Bytes::from_static(&[1, 0])).await.unwrap();
    p.send_activity_end(&s).await.unwrap();
    p.send_activity_end(&s).await.unwrap();
    p.inject_text(&s, "bonjour", &InjectTextOptions::default())
        .await
        .unwrap();
    assert_eq!(next(&mut ws).await["type"], "input_audio_buffer.append");
    assert_eq!(next(&mut ws).await["type"], "input_audio_buffer.commit");
    let item = next(&mut ws).await;
    assert_eq!(item["item"]["role"], "developer");
    assert!(
        item["item"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("“bonjour”")
    );
    assert_eq!(next(&mut ws).await["type"], "response.create");
    p.close().await.unwrap();
}

#[tokio::test]
async fn hosted_step_waits_for_all_results_and_preserves_call_order() {
    let (p, l) = setup(MetaDelegation::Responses).await;
    let s = session();
    let mut opts = options();
    opts.tools = Some(vec![
        json!({"name":"lookup","description":"Look up a value"}),
    ]);
    let (tx, mut rx) = mpsc::unbounded_channel();
    p.on_tool_call(Arc::new(move |_, id, _, _| {
        tx.send(id).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let (mut ws, h) = open(&p, l, &s, &opts).await;
    assert_eq!(h["delegation"]["responses"]["tools"][0]["type"], "function");
    for id in ["a", "b"] {
        emit(&mut ws,json!({"type":"delegation.tool_call","delegation_id":"dlg","call_id":id,"name":"lookup","arguments":"{}"})).await;
    }
    emit(
        &mut ws,
        json!({"type":"delegation.response.done","status":"completed","delegation_id":"dlg"}),
    )
    .await;
    for id in ["a", "b"] {
        assert_eq!(
            timeout(Duration::from_secs(2), rx.recv())
                .await
                .unwrap()
                .unwrap(),
            id
        );
    }
    p.submit_tool_result(&s, "b", "second").await.unwrap();
    p.submit_tool_result(&s, "b", "duplicate").await.unwrap();
    p.submit_tool_error(&s, "a", "first").await.unwrap();
    for (id, output) in [("a", "first"), ("b", "second")] {
        let item = next(&mut ws).await;
        assert_eq!(item["type"], "delegation.item.create");
        assert_eq!(item["item"]["call_id"], id);
        assert_eq!(
            item["item"]["output"],
            json!({"type":"text","value":output})
        );
    }
    assert_eq!(next(&mut ws).await["type"], "delegation.response.create");
    p.close().await.unwrap();
}

#[tokio::test]
async fn invalid_audio_contract_is_rejected_before_connecting() {
    let (p, _listener) = setup(MetaDelegation::Disabled).await;
    let s = session();
    let result = p.connect(Arc::clone(&s), &ConnectOptions::default()).await;
    assert!(result.unwrap_err().to_string().contains("24000"));
    let mut opts = options();
    opts.tools = Some(vec![json!({"name":"not_enabled"})]);
    assert!(
        p.connect(s, &opts)
            .await
            .unwrap_err()
            .to_string()
            .contains("RESPONSES")
    );
}

#[tokio::test]
async fn long_delegation_output_is_complete_before_one_spoken_reply() {
    let (p, l) = setup(MetaDelegation::Client).await;
    let s = session();
    let (mut ws, h) = open(&p, l, &s, &options()).await;
    assert_eq!(h["delegation"]["type"], "CLIENT");
    let text = "Écoutez la suite. ".repeat(160);
    p.submit_delegation_output(&s, "opaque-1", &text, true)
        .await
        .unwrap();
    let mut joined = String::new();
    for _ in 0..10 {
        let msg = next(&mut ws).await;
        if msg["type"] == "response.create" {
            break;
        }
        assert_eq!(msg["item"]["role"], "delegation_output");
        assert_eq!(msg["item"]["delegation_id"], "opaque-1");
        let part = msg["item"]["content"][0]["text"].as_str().unwrap();
        assert!(part.len() <= 1024);
        joined.push_str(part);
    }
    assert_eq!(joined, text);
    p.send_audio(&s, Bytes::from_static(&[1, 0])).await.unwrap();
    assert_eq!(next(&mut ws).await["type"], "input_audio_buffer.append");
    p.close().await.unwrap();
}

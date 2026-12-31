//! Qwen Audio Live duplex wire protocol.
#![cfg(feature = "live")]
#![expect(
    clippy::unwrap_used,
    reason = "The script pins each successful handshake and callback."
)]
use roomkit::{
    model::{ChannelId, Metadata, ParticipantId, RoomId},
    voice::{VoiceSession, VoiceSessionOptions},
};
use roomkit_providers_client::harness::websocket::{Frame, WebSocketPeer};
use roomkit_providers_openai::live::{QwenLiveConfig, QwenLiveProvider};
use roomkit_realtime::{ConnectOptions, RealtimeVoiceProvider};
use serde_json::{Value, json};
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

async fn next<T>(rx: &mut mpsc::UnboundedReceiver<T>) -> T {
    timeout(Duration::from_secs(3), rx.recv())
        .await
        .unwrap()
        .unwrap()
}

/// Open a session whose first update must be `expected`, then hang up.
async fn opens_with(
    configure: impl FnOnce(&mut QwenLiveConfig),
    options: ConnectOptions,
    expected: Value,
) {
    let peer = WebSocketPeer::serving(vec![
        Frame::Client(json!({"type":"session.update","event_id":"0","session":expected})),
        Frame::Server(json!({"type":"session.updated","session":{"id":"remote"}})),
        Frame::Client(json!({"type":"session.close","event_id":"1"})),
        Frame::Server(json!({"type":"session.closed","usage":{"seconds":1}})),
        Frame::ClientClose(None),
    ])
    .await;
    let mut config = QwenLiveConfig::new(KEY);
    config.base_url = Some(peer.url().clone());
    configure(&mut config);
    let p = QwenLiveProvider::new(config).unwrap();
    let s = session();
    p.connect(Arc::clone(&s), &options).await.unwrap();
    p.disconnect(&s).await.unwrap();
    peer.finish().await.unwrap();
}

#[tokio::test]
async fn qwen_separates_speaker_turns_and_receives_usage_at_hangup() {
    let peer = WebSocketPeer::serving(vec![
        Frame::Client(json!({"type":"session.update","event_id":"0","session":{
            "modalities":["text","audio"],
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
        Frame::Server(json!({"type":"session.closed","usage":{
            "seconds":7,"active_seconds":4.5,"paused_seconds":2.5
        }})),
        Frame::ClientClose(None),
    ])
    .await;
    let mut config = QwenLiveConfig::new(KEY);
    config.base_url = Some(peer.url().clone());
    config.turn_gap = Duration::from_millis(150);
    let p = QwenLiveProvider::new(config).unwrap();
    assert_eq!(p.model_name(), "qwen-audio-4-live");
    let (tx, mut rx) = mpsc::unbounded_channel();
    p.on_transcription(Arc::new(move |_, text, role, done| {
        if done {
            tx.send((json!(role), text)).unwrap();
        }
        Box::pin(async { Ok(()) })
    }));
    let s = session();
    p.connect(Arc::clone(&s), &ConnectOptions::default())
        .await
        .unwrap();
    assert_eq!(s.last_usage().get("live_seconds"), Some(&json!(1)));
    p.send_audio(&s, vec![0, 1].into()).await.unwrap();
    let results = [next(&mut rx).await, next(&mut rx).await];
    assert!(results.contains(&(json!("user"), "one two".into())));
    assert!(results.contains(&(json!("assistant"), "reply".into())));
    p.disconnect(&s).await.unwrap();
    let usage = s.last_usage();
    for (key, seconds) in [
        ("live_seconds", json!(7)),
        ("active_seconds", json!(4.5)),
        ("paused_seconds", json!(2.5)),
    ] {
        assert_eq!(usage.get(key), Some(&seconds));
    }
    peer.finish().await.unwrap();
}

#[tokio::test]
async fn model_3_1_keeps_its_own_session_settings() {
    opens_with(
        |config| config.model = "qwen-audio-3.1-live".into(),
        ConnectOptions {
            system_prompt: Some("Be brief.".into()),
            ..Default::default()
        },
        json!({
            "model":"qwen-audio-4.0-realtime-preview",
            "turn_detection":{"type":"duplex"},"modalities":["text","audio"],
            "delegation":{"type":"responses","responses":{"model":"qwen4-max"}},
            "instructions":"Be brief."
        }),
    )
    .await;
}

#[tokio::test]
async fn a_voice_only_session_opens_with_its_history_and_standby() {
    let history = json!([
        {"role":"system","content":"not spoken"},
        {"role":"user","text":"A table for two."},
        {"role":"assistant","content":"Which day?"},
        {"role":"user","text":" "}
    ]);
    opens_with(
        |config| {
            config.backend_model = None;
            config.idle_timeout_s = Some(10);
            config.wake_threshold = 0.25;
        },
        ConnectOptions {
            system_prompt: Some("Take bookings.".into()),
            voice: Some("nanchuan".into()),
            provider_config: Some(Metadata::from_iter([("history".into(), history)])),
            ..Default::default()
        },
        json!({
            "modalities":["text","audio"],"delegation":{"type":"none"},
            "instructions":"Take bookings.","voice":"nanchuan",
            "idle_timeout_s":10,"wake_policy":{"type":"speech","vad_threshold":0.25},
            "input":[
                {"type":"message","role":"user",
                 "content":[{"type":"input_text","text":"A table for two."}]},
                {"type":"message","role":"assistant",
                 "content":[{"type":"output_text","text":"Which day?"}]}
            ]
        }),
    )
    .await;
}

#[tokio::test]
async fn a_system_prompt_keeps_the_delegation_policy() {
    // The service drops its own policy as soon as a session has instructions.
    for (policy, prompt, expected) in [
        (
            Some("Delegate sums."),
            "Be brief.",
            "Be brief.\n\nDelegate sums.",
        ),
        (Some(""), "Be brief.", "Be brief."),
        (Some("Delegate sums."), "", ""),
    ] {
        opens_with(
            |config| config.delegation_policy = policy.map(str::to_owned),
            ConnectOptions {
                system_prompt: Some(prompt.into()),
                ..Default::default()
            },
            json!({
                "modalities":["text","audio"],
                "delegation":{"type":"responses","responses":{"model":"qwen4-max"}},
                "instructions":expected
            }),
        )
        .await;
    }
}

#[tokio::test]
async fn history_keeps_the_latest_messages_within_the_service_limits() {
    let (seen, mut updates) = mpsc::unbounded_channel();
    let entries = |count: usize, size: usize| -> Vec<Value> {
        (0..count)
            .map(|i| json!({"role":"user","text":format!("{i} {}", "x".repeat(size))}))
            .collect()
    };
    for (history, kept, oldest) in [
        (entries(130, 0), 128, "2 "),
        // Each message is a little over a third of the limit.
        (entries(5, 360_000), 2, "3 x"),
    ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let seen = seen.clone();
        let peer = tokio::spawn(async move {
            use futures_util::{SinkExt, StreamExt};
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let raw = ws.next().await.unwrap().unwrap().into_text().unwrap();
            seen.send(serde_json::from_str::<Value>(&raw).unwrap())
                .unwrap();
            ws.send(r#"{"type":"session.updated"}"#.into())
                .await
                .unwrap();
            while let Some(Ok(message)) = ws.next().await {
                if message.is_text() {
                    ws.send(r#"{"type":"session.closed"}"#.into())
                        .await
                        .unwrap();
                }
            }
        });
        let mut config = QwenLiveConfig::new(KEY);
        config.base_url = Some(format!("ws://{address}"));
        let p = QwenLiveProvider::new(config).unwrap();
        let s = session();
        let options = ConnectOptions {
            provider_config: Some(Metadata::from_iter([("history".into(), json!(history))])),
            ..Default::default()
        };
        p.connect(Arc::clone(&s), &options).await.unwrap();
        p.disconnect(&s).await.unwrap();
        peer.await.unwrap();
        let update = next(&mut updates).await;
        let input = update["session"]["input"].as_array().unwrap();
        assert_eq!(input.len(), kept);
        let text = input[0]["content"][0]["text"].as_str().unwrap();
        assert!(text.starts_with(oldest));
        assert!(update["session"]["input"].to_string().len() <= 1024 * 1024);
    }
}

#[tokio::test]
async fn a_call_runs_once_and_standby_passes_without_an_error() {
    let call = |event: &str| {
        Frame::Server(json!({"type":"session.event","event_id":event,"event":{
            "type":"response.output_item.done","item":{
                "type":"function_call","name":"stock","call_id":"c1","arguments":"{\"item\":\"umbrella\"}"
            }
        }}))
    };
    let backend = |event: Value| {
        Frame::Server(json!({"type":"response.event","delegation_id":"d1","event":event}))
    };
    let peer = WebSocketPeer::serving(vec![
        Frame::Client(json!({"type":"session.update","event_id":"0","session":{
            "modalities":["text","audio"],
            "delegation":{"type":"responses","responses":{"model":"qwen4-max"}},
            "tools":[{"type":"function","name":"stock","parameters":{"type":"object","properties":{}}}]
        }})),
        Frame::Server(json!({"type":"session.updated"})),
        Frame::Server(json!({"type":"session.paused"})),
        Frame::Server(json!({"type":"session.usage.updated",
            "usage":{"seconds":9,"active_seconds":5,"paused_seconds":4},
            "context_window":{"usage_ratio":0.12}})),
        Frame::Server(json!({"type":"session.resumed"})),
        Frame::Server(json!({"type":"session.delegation.created","delegation_id":"d1"})),
        // One round is not the task: a second announcement is still a repeat.
        backend(json!({"type":"response.completed","response":{"usage":{"total_tokens":3}}})),
        backend(json!({"type":"task.updated","task_status":"in_progress"})),
        Frame::Server(json!({"type":"session.delegation.created","delegation_id":"d1"})),
        backend(json!({"type":"task.updated","task_status":"completed"})),
        call("e1"),
        call("e2"),
        Frame::Client(json!({"type":"session.item.create","event_id":"1","item":{
            "type":"function_call_output","call_id":"c1","output":"37"
        }})),
        Frame::Client(json!({"type":"session.close","event_id":"2"})),
        Frame::Server(json!({"type":"session.closed","usage":{"seconds":10}})),
        Frame::ClientClose(None),
    ])
    .await;
    let mut config = QwenLiveConfig::new(KEY);
    config.base_url = Some(peer.url().clone());
    config.frontend_tools = true;
    let p = QwenLiveProvider::new(config).unwrap();
    let (tx, mut seen) = mpsc::unbounded_channel();
    let calls = tx.clone();
    p.on_tool_call(Arc::new(move |_, id, name, _| {
        calls.send(format!("tool {id} {name}")).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let delegations = tx.clone();
    p.on_delegation(Arc::new(move |_, id, _| {
        delegations.send(format!("delegation {id}")).unwrap();
        Box::pin(async { Ok(()) })
    }));
    p.on_error(Arc::new(move |_, code, _| {
        tx.send(format!("error {code}")).unwrap();
    }));
    let s = session();
    let options = ConnectOptions {
        tools: Some(vec![json!({"name":"stock"})]),
        ..Default::default()
    };
    p.connect(Arc::clone(&s), &options).await.unwrap();
    assert_eq!(next(&mut seen).await, "delegation d1");
    assert_eq!(next(&mut seen).await, "tool c1 stock");
    p.submit_tool_result(&s, "c1", "37").await.unwrap();
    p.disconnect(&s).await.unwrap();
    assert!(seen.try_recv().is_err());
    let usage = s.last_usage();
    assert_eq!(usage.get("paused_seconds"), Some(&json!(4)));
    assert_eq!(usage.get("context_usage_ratio"), Some(&json!(0.12)));
    assert_eq!(
        usage.get("backend"),
        Some(&json!({"model":"qwen4-max","total_tokens":3}))
    );
    peer.finish().await.unwrap();
}

#[tokio::test]
async fn settings_a_model_does_not_have_are_refused_before_connecting() {
    let refused = |change: fn(&mut QwenLiveConfig)| {
        let mut config = QwenLiveConfig::new(KEY);
        change(&mut config);
        QwenLiveProvider::new(config).is_err()
    };
    assert!(!refused(|_| {}));
    let unusable: [fn(&mut QwenLiveConfig); 10] = [
        |c| c.model = "qwen-audio-5-live".into(),
        |c| c.region = "eu-central-1".into(),
        |c| c.backend_model = Some(" ".into()),
        |c| c.idle_timeout_s = Some(4),
        |c| c.idle_timeout_s = Some(61),
        |c| c.wake_threshold = 1.1,
        |c| c.wake_threshold = f64::NAN,
        |c| c.turn_gap = Duration::ZERO,
        |c| {
            c.model = "qwen-audio-3.1-live".into();
            c.backend_model = None;
        },
        |c| {
            c.model = "qwen-audio-3.1-live".into();
            c.idle_timeout_s = Some(10);
        },
    ];
    for change in unusable {
        assert!(refused(change));
    }
    let mut config = QwenLiveConfig::new(KEY);
    config.model = "qwen-audio-3.1-live".into();
    let p = QwenLiveProvider::new(config).unwrap();
    for settings in [
        json!({"history":[{"role":"user","text":"Hello"}]}),
        json!({"history":"Hello"}),
        json!({"input":[]}),
    ] {
        let options = ConnectOptions {
            provider_config: settings.as_object().cloned(),
            ..Default::default()
        };
        assert!(p.connect(session(), &options).await.is_err());
    }
}

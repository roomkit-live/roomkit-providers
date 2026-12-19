#![expect(
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "The shared test helpers require the known fields and configuration of the checked-in transcript."
)]

use roomkit::voice::{VoiceSession, VoiceSessionOptions, VoiceSessionState};
use roomkit_ai::{AiImagePart, AiTextPart, ToolResultPart};
use roomkit_providers_client::harness::websocket::{Frame, WebSocketPeer};
use roomkit_providers_openai::live::{HostedReasoning, OpenAILiveProvider, OpenAiLiveConfig};
use roomkit_realtime::{ConnectOptions, RealtimeVoiceProvider};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::time::{Duration, timeout};

#[derive(Deserialize)]
struct Case {
    name: String,
    frames: Vec<Frame>,
    expected: Value,
}

fn case(name: &str) -> Case {
    #[derive(Deserialize)]
    struct Fixture {
        cases: Vec<Case>,
    }
    serde_json::from_str::<Fixture>(include_str!("../fixtures/python_live_cases.json"))
        .unwrap()
        .cases
        .into_iter()
        .find(|case| case.name == name)
        .unwrap()
}

fn session() -> Arc<VoiceSession> {
    Arc::new(VoiceSession::new(
        "session".into(),
        roomkit::model::RoomId::new("room").unwrap(),
        roomkit::model::ParticipantId::new("participant").unwrap(),
        roomkit::model::ChannelId::new("voice").unwrap(),
        VoiceSessionOptions::default(),
    ))
}

fn options() -> ConnectOptions {
    ConnectOptions {
        system_prompt: Some("Delegate lookups.".into()),
        voice: Some("marin".into()),
        output_sample_rate: 16000,
        tools: Some(vec![
            json!({"name":"lookup","description":"Look up the current test value.","parameters":{"type":"object","properties":{}}}),
        ]),
        ..Default::default()
    }
}

fn provider(url: &str) -> OpenAILiveProvider {
    let mut backend = HostedReasoning::new("gpt-5.6-terra");
    backend.instructions = Some("Use the lookup tool.".into());
    let mut config = OpenAiLiveConfig::hosted("offline", backend);
    url.clone_into(&mut config.base_url);
    OpenAILiveProvider::new(config).unwrap()
}

#[tokio::test]
async fn hosted_run_resumes_and_accounts_for_both_models() {
    let case = case("hosted_tool_result");
    let peer = WebSocketPeer::serving(case.frames).await;
    let provider = provider(&peer.url());
    let session = session();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let audio = tx.clone();
    provider.on_audio(Arc::new(move |_, pcm| {
        assert_eq!(&pcm[..], &[0, 0, 16, 0]);
        audio.send(json!(["audio", "AAAQAA=="])).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let delegation = tx.clone();
    provider.on_delegation(Arc::new(move |_, id, target| {
        delegation.send(json!(["delegation", id, target])).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let tool = tx.clone();
    provider.on_tool_call(Arc::new(move |_, id, name, args| {
        let roomkit_realtime::RealtimeToolArguments::Object(object) = args else {
            panic!("expected object")
        };
        tool.send(json!(["tool", id, name, object])).unwrap();
        Box::pin(async { Ok(()) })
    }));
    provider.on_usage(Arc::new(move |_, usage| {
        tx.send(json!(["usage", usage])).unwrap();
        Box::pin(async { Ok(()) })
    }));
    timeout(Duration::from_secs(5), async {
        provider
            .connect(Arc::clone(&session), &options())
            .await
            .unwrap();
        provider
            .send_audio(&session, vec![0, 0, 16, 0].into())
            .await
            .unwrap();
        for expected in case.expected["events"].as_array().unwrap() {
            assert_eq!(rx.recv().await.as_ref(), Some(expected));
            match expected[0].as_str() {
                Some("tool") => provider
                    .submit_tool_result(&session, "call-1", r#"{"value":"seven"}"#)
                    .await
                    .unwrap(),
                Some("usage") if expected[1].get("live_seconds").is_none() => {
                    provider.disconnect(&session).await.unwrap();
                }
                _ => {}
            }
        }
        peer.finish().await.unwrap();
        assert_eq!(session.state(), VoiceSessionState::Ended);
    })
    .await
    .unwrap();
}

// Python: tests/test_openai_live.py::TestDelegation::test_a_result_s_images_reach_the_backend_in_its_output
#[tokio::test]
async fn a_result_s_images_reach_the_backend_in_its_output() {
    let mut case = case("hosted_tool_result");
    for frame in &mut case.frames {
        if let Frame::Client(event) = frame
            && event["item"]["type"] == "function_call_output"
        {
            event["item"]["output"] = json!([
                {"type":"input_text","text":"the screen"},
                {"type":"input_image","image_url":"data:image/png;base64,AAAA"},
            ]);
        }
    }
    let peer = WebSocketPeer::serving(case.frames).await;
    let provider = provider(&peer.url());
    assert!(provider.supports_tool_result_images());
    let session = session();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let tool = tx.clone();
    provider.on_tool_call(Arc::new(move |_, id, _, _| {
        tool.send(json!(["tool", id])).unwrap();
        Box::pin(async { Ok(()) })
    }));
    provider.on_usage(Arc::new(move |_, usage| {
        tx.send(json!(["usage", usage])).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let parts = [
        ToolResultPart::Text(AiTextPart::new("the screen")),
        ToolResultPart::Image(AiImagePart {
            url: "data:image/png;base64,AAAA".into(),
            mime_type: Some("image/png".into()),
        }),
    ];
    timeout(Duration::from_secs(5), async {
        provider
            .connect(Arc::clone(&session), &options())
            .await
            .unwrap();
        provider
            .send_audio(&session, vec![0, 0, 16, 0].into())
            .await
            .unwrap();
        while let Some(event) = rx.recv().await {
            match event[0].as_str() {
                Some("tool") => provider
                    .submit_tool_parts(&session, "call-1", &parts)
                    .await
                    .unwrap(),
                Some("usage") if event[1].get("live_seconds").is_none() => {
                    provider.disconnect(&session).await.unwrap();
                }
                Some("usage") => break,
                _ => {}
            }
        }
        peer.finish().await.unwrap();
    })
    .await
    .unwrap();
}

#[test]
fn an_integrator_s_backend_reads_no_image_through_the_provider() {
    let config = OpenAiLiveConfig::integrator("offline");
    let provider = OpenAILiveProvider::new(config).unwrap();
    assert!(!provider.supports_tool_result_images());
}

// These two lifecycle captures were made in client-delegation mode. Only the
// delegation setting in the opening request and its echo changes for hosted.
fn hosted_lifecycle(name: &str) -> Case {
    let mut lifecycle = case(name);
    let Frame::Client(start) = case("hosted_tool_result").frames.remove(0) else {
        panic!("session.start")
    };
    for frame in &mut lifecycle.frames {
        if let Frame::Client(event) | Frame::Server(event) = frame
            && event["session"].is_object()
        {
            assert_eq!(event["session"]["delegation"], json!({"type":"client"}));
            event["session"]["delegation"] = start["session"]["delegation"].clone();
        }
    }
    lifecycle
}

#[tokio::test]
async fn service_refusal_closes_the_opening_socket() {
    let case = hosted_lifecycle("rejected_start");
    let peer = WebSocketPeer::serving(case.frames).await;
    let provider = provider(&peer.url());
    let session = session();
    let error = provider
        .connect(Arc::clone(&session), &options())
        .await
        .unwrap_err();
    assert_eq!(
        json!(["connect_error", error.to_string()]),
        case.expected["events"][0]
    );
    peer.finish().await.unwrap();
    provider.close().await.unwrap();
    assert_eq!(session.state(), VoiceSessionState::Ended);
}
#[tokio::test]
async fn peer_close_is_acknowledged_and_reported_once() {
    let case = hosted_lifecycle("peer_closes");
    let peer = WebSocketPeer::serving(case.frames).await;
    let provider = provider(&peer.url());
    let session = session();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    provider.on_error(Arc::new(move |_, code, _| {
        tx.send(json!(["error", code])).unwrap();
    }));
    provider
        .connect(Arc::clone(&session), &options())
        .await
        .unwrap();
    assert_eq!(
        timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap(),
        case.expected["events"][0]
    );
    peer.finish().await.unwrap();
    provider.close().await.unwrap();
    assert!(rx.try_recv().is_err());
    assert_eq!(session.state(), VoiceSessionState::Ended);
}

mod integrator;
mod lifecycle;
mod operations;
mod server;

mod turns;

#[test]
fn hosted_identity_timing_and_catalogs() {
    let provider = provider("ws://localhost");
    assert_eq!(provider.name(), "OpenAILiveProvider");
    assert_eq!(provider.model_name(), "gpt-live-1.1");
    assert!(provider.full_duplex() && provider.supports_tools());
    assert!(
        !provider.supports_integrator_delegation() && !provider.supports_mid_session_reconfigure()
    );
    let models = OpenAILiveProvider::available_models();
    assert_eq!(
        models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        ["gpt-live-1.2", "gpt-live-1.1", "gpt-live-1"]
    );
    assert!(models.iter().all(|m| m.supports_vision == Some(false)));
    let voices = OpenAILiveProvider::available_voices();
    assert_eq!(voices.len(), 33);
    for (id, gender) in [("tanyang", "male"), ("bailin", "female")] {
        assert!(
            voices
                .iter()
                .any(|v| v.id == id && v.gender.as_deref() == Some(gender))
        );
    }
    for id in [
        "tanyang", "bailin", "senda", "lino", "yaz", "orkun", "sandeul", "aabha", "yomna", "nader",
    ] {
        assert!(voices.iter().any(|v| v.id == id), "{id}");
    }
    assert!(
        voices
            .iter()
            .any(|v| v.id == "brise" && v.language.as_deref() == Some("fr"))
    );
    let mut config = OpenAiLiveConfig::hosted("offline", HostedReasoning::new("r"));
    config.turn_gap = Duration::ZERO;
    assert!(OpenAILiveProvider::new(config).is_err());
}

#[tokio::test]
async fn g711_and_backend_errors_use_the_active_connection() {
    let (listener, provider) = server::setup(Duration::from_secs(1), Duration::from_secs(1)).await;
    let (records, mut received) = tokio::sync::mpsc::unbounded_channel();
    let audio = records.clone();
    provider.on_audio(Arc::new(move |_, bytes| {
        audio.send(json!(bytes.to_vec())).unwrap();
        Box::pin(async { Ok(()) })
    }));
    provider.on_error(Arc::new(move |_, code, msg| {
        records.send(json!([code, msg])).unwrap();
    }));
    let serve = tokio::spawn(async move {
        let (mut socket, start) = server::accept(&listener).await;
        assert_eq!(
            start.pointer("/session/audio/format").unwrap(),
            &json!({"type":"audio/pcmu","rate":8000})
        );
        server::started(&mut socket, "mu").await;
        assert_eq!(
            server::read(&mut socket).await,
            json!({"type":"session.input_audio.append","audio":"/wA="})
        );
        server::send(
            &mut socket,
            json!({"type":"session.output_audio.delta","delta":"/wA="}),
        )
        .await;
        server::send(&mut socket,json!({"type":"response.event","event":{"type":"response.failed","response":{"error":{"message":"backend failure"}}}})).await;
        server::close(&mut socket).await;
    });
    let session = session();
    let options = ConnectOptions {
        input_sample_rate: 8000,
        output_sample_rate: 8000,
        provider_config: Some(serde_json::from_value(json!({"codec":"pcmu"})).unwrap()),
        ..Default::default()
    };
    provider
        .connect(Arc::clone(&session), &options)
        .await
        .unwrap();
    provider
        .send_audio(&session, vec![0, 0, 0, 128].into())
        .await
        .unwrap();
    assert_eq!(received.recv().await.unwrap(), json!([0, 0, 132, 130]));
    assert_eq!(
        received.recv().await.unwrap(),
        json!(["response.failed", "backend failure"])
    );
    provider.close().await.unwrap();
    serve.await.unwrap();
}
mod webrtc;

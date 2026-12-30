//! Exercise Gemini Live under the public voice contract against a local WebSocket.
#![cfg(feature = "live")]
#![expect(
    clippy::unwrap_used,
    reason = "Wire mismatches and missing callbacks must fail the test."
)]
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use roomkit::{
    model::{ChannelId, ParticipantId, RoomId},
    voice::{VoiceSession, VoiceSessionOptions, VoiceSessionState},
};
use roomkit_ai::{AiImagePart, AiTextPart, ToolResultPart};
use roomkit_providers_client::harness::websocket::{Frame, WebSocketPeer};
use roomkit_providers_gemini::live::{GeminiLiveConfig, GeminiLiveProvider};
use roomkit_realtime::{
    ConnectOptions, InjectTextOptions, InjectionStatus, RealtimeVoiceProvider, ReconfigureOptions,
    TranscriptionRole::{Assistant, User},
};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::{net::TcpListener, sync::mpsc, time::timeout};
use tokio_tungstenite::{
    accept_hdr_async,
    tungstenite::{
        Message,
        handshake::server::{Request, Response},
    },
};

fn session() -> Arc<VoiceSession> {
    Arc::new(VoiceSession::new(
        "call".into(),
        RoomId::new("room").unwrap(),
        ParticipantId::new("user").unwrap(),
        ChannelId::new("voice").unwrap(),
        VoiceSessionOptions::default(),
    ))
}
fn provider(url: String) -> GeminiLiveProvider {
    let mut config = GeminiLiveConfig::new("test-key");
    config.base_url = url;
    GeminiLiveProvider::new(config).unwrap()
}

fn provider_for(url: String, model: &str) -> GeminiLiveProvider {
    let mut config = GeminiLiveConfig::new("test-key");
    config.base_url = url;
    model.clone_into(&mut config.model);
    GeminiLiveProvider::new(config).unwrap()
}

fn setup() -> Value {
    setup_for("models/gemini-4-live")
}

fn setup_for(model: &str) -> Value {
    json!({"setup":{"model":model,"generationConfig":{"responseModalities":["AUDIO"]},
        "inputAudioTranscription":{}, "outputAudioTranscription":{},
        "sessionResumption":{}, "contextWindowCompression":{"slidingWindow":{}}}})
}
async fn recv<T>(rx: &mut mpsc::UnboundedReceiver<T>) -> T {
    timeout(Duration::from_secs(3), rx.recv())
        .await
        .unwrap()
        .unwrap()
}

#[expect(
    clippy::result_large_err,
    reason = "tungstenite fixes the handshake callback's response type"
)]
fn check_key(
    req: &Request,
    res: Response,
) -> Result<Response, tokio_tungstenite::tungstenite::handshake::server::ErrorResponse> {
    if req.uri() != "/bidi"
        || req
            .headers()
            .get("x-goog-api-key")
            .and_then(|v| v.to_str().ok())
            != Some("test-key")
    {
        return Err(tokio_tungstenite::tungstenite::http::Response::builder()
            .status(401)
            .body(None)
            .unwrap());
    }
    Ok(res)
}

const BIDI: &str = "/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";

/// Google reads a short-lived token on this method and in this header only.
#[expect(
    clippy::result_large_err,
    clippy::unnecessary_wraps,
    reason = "tungstenite fixes the handshake callback's response type"
)]
fn check_token(
    req: &Request,
    res: Response,
) -> Result<Response, tokio_tungstenite::tungstenite::handshake::server::ErrorResponse> {
    assert_eq!(req.uri().to_string(), format!("{BIDI}Constrained"));
    assert_eq!(req.headers()["authorization"], "Token auth_tokens/offline");
    assert!(!req.headers().contains_key("x-goog-api-key"));
    Ok(res)
}

#[tokio::test]
async fn a_short_lived_token_opens_the_call_and_its_captions() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let mut config = GeminiLiveConfig::new("auth_tokens/offline");
    config.base_url = format!("ws://{}{BIDI}", listener.local_addr().unwrap());
    config.live_captions = true;
    let provider = GeminiLiveProvider::new(config).unwrap();
    let server = tokio::spawn(async move {
        let mut models = Vec::new();
        let mut sockets = Vec::new();
        for _ in 0..2 {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = accept_hdr_async(stream, check_token).await.unwrap();
            let message = ws.next().await.unwrap().unwrap();
            let asked: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
            models.push(asked["setup"]["model"].clone());
            ws.send(Message::text(r#"{"setupComplete":{}}"#))
                .await
                .unwrap();
            sockets.push(ws);
        }
        models
    });
    let session = session();
    provider
        .connect(Arc::clone(&session), &ConnectOptions::default())
        .await
        .unwrap();
    provider
        .send_audio(&session, Bytes::from_static(&[1, 0]))
        .await
        .unwrap();
    let models = timeout(Duration::from_secs(3), server)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        models,
        ["models/gemini-4-live", "models/gemini-3.5-transcribe-live"]
    );
    provider.close().await.unwrap();
}

async fn audio_peer(listener: TcpListener) {
    let (stream, _) = listener.accept().await.unwrap();
    let mut ws = accept_hdr_async(stream, check_key).await.unwrap();
    let message = ws.next().await.unwrap().unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(message.to_text().unwrap()).unwrap(),
        setup()
    );
    ws.send(Message::binary(
        br#"{"setupComplete":{"sessionId":"google-id"}}"#.as_slice(),
    ))
    .await
    .unwrap();
    let audio = ws.next().await.unwrap().unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(audio.to_text().unwrap()).unwrap(),
        json!({"realtimeInput":{"audio":{"mimeType":"audio/pcm;rate=16000","data":"AQA="}}})
    );
    let response = json!({"serverContent":{
        "inputTranscription":{"text":"Bonjour"},
        "modelTurn":{"parts":[{"inlineData":{"mimeType":"audio/pcm;rate=24000","data":"AgA="}},
            {"inlineData":{"mimeType":"audio/pcm;rate=24000","data":"AwA="}}]},
        "outputTranscription":{"text":"Bon"}, "interactionStatus":"IN_PROGRESS", "turnComplete":true
    }});
    ws.send(Message::binary(response.to_string().into_bytes()))
        .await
        .unwrap();
    ws.send(Message::text(json!({"serverContent":{"outputTranscription":{"text":"jour !","finished":true},"interactionStatus":"IDLE"}}).to_string())).await.unwrap();
    let followup = ws.next().await.unwrap().unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(followup.to_text().unwrap()).unwrap(),
        json!({"realtimeInput":{"text":"Encore"}})
    );
    // A reported event takes the system intent (RFC §12.4), which goes
    // through `realtimeInput` as any text does.
    let event = ws.next().await.unwrap().unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(event.to_text().unwrap()).unwrap(),
        json!({"realtimeInput":{"text":"A reported event"}})
    );
    assert!(ws.next().await.unwrap().unwrap().is_close());
}

#[tokio::test]
async fn authenticated_binary_audio_and_text_turns_share_one_socket() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let provider = provider(format!("ws://{}/bidi", listener.local_addr().unwrap()));
    let server = tokio::spawn(audio_peer(listener));
    let (audio, mut heard) = mpsc::unbounded_channel();
    provider.on_audio(Arc::new(move |_, bytes| {
        audio.send(bytes).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let (words, mut transcript) = mpsc::unbounded_channel();
    provider.on_transcription(Arc::new(move |_, text, role, done| {
        if done {
            words.send((role, text)).unwrap();
        }
        Box::pin(async { Ok(()) })
    }));
    let (boundary, mut boundaries) = mpsc::unbounded_channel();
    let start = boundary.clone();
    provider.on_response_start(Arc::new(move |_| {
        start.send(true).unwrap();
        Box::pin(async { Ok(()) })
    }));
    provider.on_response_end(Arc::new(move |_| {
        boundary.send(false).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let s = session();
    provider
        .connect(Arc::clone(&s), &ConnectOptions::default())
        .await
        .unwrap();
    assert_eq!(s.state(), VoiceSessionState::Active);
    assert_eq!(
        s.provider_session_id.lock().unwrap().as_deref(),
        Some("google-id")
    );
    assert!(
        provider
            .connect(session(), &ConnectOptions::default())
            .await
            .is_err()
    );
    assert!(
        provider
            .send_audio(&s, Bytes::from_static(&[1]))
            .await
            .is_err()
    );
    provider
        .send_audio(&s, Bytes::from_static(&[1, 0]))
        .await
        .unwrap();
    assert_eq!(recv(&mut heard).await.as_ref(), &[2, 0]);
    assert_eq!(recv(&mut heard).await.as_ref(), &[3, 0]);
    assert_eq!(recv(&mut transcript).await, (User, "Bonjour".into()));
    assert_eq!(recv(&mut transcript).await, (Assistant, "Bon".into()));
    assert_eq!(recv(&mut transcript).await, (Assistant, "jour !".into()));
    assert!(recv(&mut boundaries).await);
    assert!(!recv(&mut boundaries).await);
    assert!(boundaries.try_recv().is_err());
    provider
        .inject_text(&s, "Encore", &InjectTextOptions::default())
        .await
        .unwrap();
    assert_eq!(provider.event_role(), "system");
    let event = InjectTextOptions {
        role: roomkit_realtime::EVENT_INTENT.into(),
        silent: false,
    };
    provider
        .inject_text(&s, "A reported event", &event)
        .await
        .unwrap();
    provider.disconnect(&s).await.unwrap();
    assert_eq!(s.state(), VoiceSessionState::Ended);
    assert_eq!(
        provider
            .inject_text(&s, "Encore", &InjectTextOptions::default())
            .await
            .unwrap()
            .unwrap()
            .status,
        InjectionStatus::NotSent
    );
    server.await.unwrap();
}

#[tokio::test]
async fn function_results_cancellation_and_context_updates() {
    let peer = WebSocketPeer::serving(vec![
        Frame::Client(json!({"setup":{
            "model":"models/gemini-4-live","systemInstruction":{"parts":[{"text":"Speak French"}]},
            "generationConfig":{"responseModalities":["AUDIO"],"thinkingConfig":{"thinkingLevel":"LOW"},
                "speechConfig":{"voiceConfig":{"prebuiltVoiceConfig":{"voiceName":"Kore"}}}},
            "inputAudioTranscription":{},"outputAudioTranscription":{},
            "sessionResumption":{},"contextWindowCompression":{"slidingWindow":{}},
            "tools":[{"functionDeclarations":[{"name":"lookup","description":"Look up an order",
                "parameters":{"type":"OBJECT","properties":{"id":{"type":"STRING"}}}}]}]
        }})),
        Frame::Server(json!({"setupComplete":{}})),
        Frame::Client(json!({"clientContent":{"turns":[{"role":"user","parts":[{"text":"My order"}]},{"role":"model","parts":[{"text":"Ok"}]}],"turnComplete":false}})),
        Frame::Server(json!({"serverContent":{"inputTranscription":{"text":"Find it"}}})),
        Frame::Server(json!({"toolCall":{"functionCalls":[{"name":"lookup","id":"first","args":{"id":"42"}},
            {"name":"lookup","id":"second","args":{"id":"43"}}]}})),
        Frame::Server(json!({"toolCallCancellation":{"ids":["second"]}})),
        Frame::Client(json!({"toolResponse":{"functionResponses":[{"id":"first","name":"lookup","response":{"result":"shipped"}}]}})),
        Frame::Client(json!({"contextUpdate":{"systemInstruction":{"parts":[{"text":"Speak English"}]},"tools":{"tools":[]}}})),
        Frame::ClientClose(None),
    ]).await;
    let p = provider(peer.url());
    let finalized = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen = Arc::clone(&finalized);
    p.on_transcription(Arc::new(move |_, text, role, done| {
        if done && role == User && text == "Find it" {
            seen.store(true, std::sync::atomic::Ordering::Release);
        }
        Box::pin(async { Ok(()) })
    }));
    let (call, mut calls) = mpsc::unbounded_channel();
    p.on_tool_call(Arc::new(move |_, id, name, args| {
        assert!(finalized.load(std::sync::atomic::Ordering::Acquire));
        call.send((id, name, args)).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let (cancel, mut cancelled) = mpsc::unbounded_channel();
    p.on_tool_call_cancelled(Arc::new(move |_, ids| {
        cancel.send(ids).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let s = session();
    p.connect(
        Arc::clone(&s),
        &ConnectOptions {
            system_prompt: Some("Speak French".into()),
            voice: Some("Kore".into()),
            provider_config: Some(
                [("thinking_level".into(), json!("low")), ("history".into(),json!([
                    {"role":"user","text":"My order"},{"role":"system","text":"ignored"},{"role":"assistant","text":"Ok"}
                ]))]
                    .into_iter()
                    .collect(),
            ),
            tools: Some(vec![
                json!({"name":"lookup","description":"Look up an order",
            "parameters":{"type":"object","properties":{"id":{"type":"string"}}}}),
            ]),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let (id, name, args) = recv(&mut calls).await;
    assert_eq!(name, "lookup");
    assert_eq!(
        args,
        roomkit_realtime::RealtimeToolArguments::Object(
            [("id".into(), json!("42"))].into_iter().collect()
        )
    );
    assert_eq!(recv(&mut cancelled).await, ["second"]);
    p.submit_tool_result(&s, "second", "stale").await.unwrap();
    p.submit_tool_result(&s, &id, "shipped").await.unwrap();
    p.reconfigure(
        Arc::clone(&s),
        &ReconfigureOptions {
            system_prompt: Some("Speak English".into()),
            tools: Some(vec![]),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    p.close().await.unwrap();
    peer.finish().await.unwrap();
}

// Python: tests/test_providers/test_gemini_realtime.py::TestGeminiLiveProvider::test_a_result_s_images_go_as_parts_of_its_response
// and ::test_an_image_at_an_address_stays_its_mark.
#[tokio::test]
async fn a_result_s_images_go_as_parts_of_its_function_response() {
    let peer = WebSocketPeer::serving(vec![
        Frame::Client(setup()),
        Frame::Server(json!({"setupComplete":{}})),
        Frame::Server(json!({"toolCall":{"functionCalls":[{"name":"look","id":"c1","args":{}}]}})),
        Frame::Client(
            json!({"toolResponse":{"functionResponses":[{"id":"c1","name":"look",
            "response":{"result":"the screen\n[image]"},
            "parts":[{"inlineData":{"mimeType":"image/png","data":"iVBORw0K"}}]}]}}),
        ),
        Frame::ClientClose(None),
    ])
    .await;
    let p = provider(peer.url());
    let (call, mut calls) = mpsc::unbounded_channel();
    p.on_tool_call(Arc::new(move |_, id, _, _| {
        call.send(id).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let s = session();
    p.connect(Arc::clone(&s), &ConnectOptions::default())
        .await
        .unwrap();
    let id = recv(&mut calls).await;
    let parts = [
        ToolResultPart::Text(AiTextPart::new("the screen")),
        ToolResultPart::Image(AiImagePart {
            url: "data:image/png;base64,iVBORw0K".into(),
            mime_type: Some("image/png".into()),
        }),
        // Only a data URI's bytes go: this one stays its mark.
        ToolResultPart::Image(AiImagePart {
            url: "https://example.com/a.png".into(),
            mime_type: Some("image/png".into()),
        }),
    ];
    p.submit_tool_parts(&s, &id, &parts).await.unwrap();
    p.close().await.unwrap();
    peer.finish().await.unwrap();
}

#[test]
fn only_the_3_8_models_take_a_result_s_images() {
    for (model, reads) in [
        ("gemini-3.8-live", true),
        ("models/gemini-3.8-live-extended-thinking", true),
        ("gemini-4-live", false),
        ("gemini-live-1", false),
        ("gemini-2.5-flash-native-audio-preview-12-2025", false),
    ] {
        let mut config = GeminiLiveConfig::new("test-key");
        config.model = model.into();
        let provider = GeminiLiveProvider::new(config).unwrap();
        assert_eq!(provider.supports_tool_result_images(), reads, "{model}");
    }
}

#[tokio::test]
async fn refused_setup_ends_the_session() {
    let peer = WebSocketPeer::serving(vec![
        Frame::Client(setup()),
        Frame::ServerClose(roomkit_providers_client::harness::websocket::Close {
            code: 1008,
            reason: "model unavailable for test-key".into(),
        }),
    ])
    .await;
    let p = provider(peer.url());
    let s = session();
    let result = p
        .connect(Arc::clone(&s), &ConnectOptions::default())
        .await
        .unwrap_err();
    assert!(result.to_string().contains("model unavailable"));
    assert!(!result.to_string().contains("test-key"));
    assert_eq!(s.state(), VoiceSessionState::Ended);
    peer.finish().await.unwrap();
}

#[test]
fn credentials_require_a_secure_endpoint_and_stay_out_of_debug() {
    for url in [
        "ws://example.com",
        "https://example.com",
        "wss://user:pass@example.com",
    ] {
        let mut cfg = GeminiLiveConfig::new("test-key");
        url.clone_into(&mut cfg.base_url);
        assert!(GeminiLiveProvider::new(cfg).is_err());
    }
    assert!(GeminiLiveProvider::new(GeminiLiveConfig::new(" ")).is_err());
    let cfg = GeminiLiveConfig::new("test-key");
    assert!(!format!("{cfg:?}").contains("test-key"));
}

#[tokio::test]
async fn interrupted_turn_matches_python_callbacks_in_order() {
    #[derive(serde::Deserialize)]
    struct Capture {
        server_content: Vec<Value>,
        callbacks: Vec<Value>,
    }
    let capture: Capture =
        serde_json::from_str(include_str!("fixtures/python_live_turn.json")).unwrap();
    let mut frames = vec![
        Frame::Client(setup()),
        Frame::Server(json!({"setupComplete":{}})),
        Frame::Client(
            json!({"realtimeInput":{"audio":{"mimeType":"audio/pcm;rate=16000","data":"AQA="}}}),
        ),
    ];
    frames.extend(
        capture
            .server_content
            .into_iter()
            .map(|content| Frame::Server(json!({"serverContent":content}))),
    );
    frames.push(Frame::ClientClose(None));
    let peer = WebSocketPeer::serving(frames).await;
    let p = provider(peer.url());
    let (tx, mut events) = mpsc::unbounded_channel();
    let words = tx.clone();
    p.on_transcription(Arc::new(move |_, text, role, done| {
        words.send(json!([role, text, done])).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let audio = tx.clone();
    p.on_audio(Arc::new(move |_, pcm| {
        use base64::{Engine, engine::general_purpose::STANDARD};
        audio.send(json!(["audio", STANDARD.encode(pcm)])).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let boundary = |kind: &'static str| -> roomkit_realtime::RealtimeSpeechStartCallback {
        let tx = tx.clone();
        Arc::new(move |_| {
            tx.send(json!([kind])).unwrap();
            Box::pin(async { Ok(()) })
        })
    };
    p.on_speech_start(boundary("speech_start"));
    p.on_response_start(boundary("response_start"));
    p.on_response_end(boundary("response_end"));
    let s = session();
    p.connect(Arc::clone(&s), &ConnectOptions::default())
        .await
        .unwrap();
    p.send_audio(&s, Bytes::from_static(&[1, 0])).await.unwrap();
    for expected in capture.callbacks {
        assert_eq!(recv(&mut events).await, expected);
    }
    p.disconnect(&s).await.unwrap();
    peer.finish().await.unwrap();
}

#[tokio::test]
async fn silent_image_context_and_usage_reach_the_same_session() {
    let peer = WebSocketPeer::serving(vec![
        Frame::Client(setup()),
        Frame::Server(json!({"setupComplete":{}})),
        Frame::Client(json!({"clientContent":{"turns":[{"role":"user","parts":[
            {"text":"Remember this photo"},
            {"inlineData":{"mimeType":"image/jpeg","data":"AQI="}}
        ]}],"turnComplete":false}})),
        Frame::Server(json!({"usageMetadata":{"promptTokenCount":17,"responseTokenCount":3,"thoughtsTokenCount":2}})),
        Frame::ClientClose(None),
    ]).await;
    let p = provider(peer.url());
    let (usage, mut reports) = mpsc::unbounded_channel();
    p.on_usage(Arc::new(move |_, snapshot| {
        usage.send(snapshot).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let s = session();
    p.connect(Arc::clone(&s), &ConnectOptions::default())
        .await
        .unwrap();
    p.inject_image(
        &s,
        Bytes::from_static(&[1, 2]),
        &roomkit_realtime::InjectImageOptions {
            mime_type: "image/jpeg".into(),
            prompt: "Remember this photo".into(),
            silent: true,
        },
    )
    .await
    .unwrap();
    let report = recv(&mut reports).await;
    assert_eq!(report, s.last_usage());
    assert_eq!(json!(report), json!({"input_tokens":17,"output_tokens":5}));
    p.disconnect(&s).await.unwrap();
    peer.finish().await.unwrap();
}

#[path = "live/captions.rs"]
mod captions;
#[path = "live/duplex.rs"]
mod duplex;
#[path = "live/live_1.rs"]
mod live_1;
#[path = "live/resumption.rs"]
mod resumption;

#[tokio::test]
async fn shares_image_bytes_and_a_question_between_microphone_frames() {
    share_image("models/gemini-4-live").await;
}

#[tokio::test]
async fn live_1_keeps_a_photo_and_its_question_together_during_audio() {
    share_image("models/gemini-live-1").await;
}

async fn share_image(model: &str) {
    use roomkit_realtime::InjectImageOptions;
    let audio =
        json!({"realtimeInput":{"audio":{"mimeType":"audio/pcm;rate=16000","data":"AQA="}}});
    let peer = WebSocketPeer::serving(vec![
        Frame::Client(setup_for(model)),
        Frame::Server(json!({"setupComplete":{}})),
        Frame::Client(audio.clone()),
        Frame::Client(json!({"clientContent":{"turns":[{"role":"user","parts":[
            {"inlineData":{"mimeType":"image/jpeg","data":"AQI="}}
        ]}],"turnComplete":false}})),
        Frame::Client(json!({"clientContent":{"turns":[{"role":"user","parts":[
            {"text":"What changed?"},{"inlineData":{"mimeType":"image/png","data":"AwQ="}}
        ]}],"turnComplete":true}})),
        Frame::Client(audio),
        Frame::ClientClose(None),
    ])
    .await;
    let p = provider_for(peer.url(), model);
    let s = session();
    let pcm = Bytes::from_static(&[1, 0]);
    p.connect(Arc::clone(&s), &ConnectOptions::default())
        .await
        .unwrap();
    p.send_audio(&s, pcm.clone()).await.unwrap();
    p.inject_image(
        &s,
        Bytes::from_static(&[1, 2]),
        &InjectImageOptions {
            mime_type: "image/jpeg".into(),
            silent: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let photo = Bytes::from_static(&[3, 4]);
    let options = InjectImageOptions {
        prompt: "What changed?".into(),
        ..Default::default()
    };
    p.inject_image(&s, photo.clone(), &options).await.unwrap();
    p.send_audio(&s, pcm).await.unwrap();
    p.disconnect(&s).await.unwrap();
    peer.finish().await.unwrap();
    assert!(p.inject_image(&s, photo, &options).await.is_err());
}

#[tokio::test]
async fn manual_activity_brackets_microphone_audio() {
    let mut expected = setup();
    expected["setup"]["realtimeInputConfig"] =
        json!({"automaticActivityDetection":{"disabled":true}});
    let peer = WebSocketPeer::serving(vec![
        Frame::Client(expected),
        Frame::Server(json!({"setupComplete":{}})),
        Frame::Client(json!({"realtimeInput":{"activityStart":{}}})),
        Frame::Client(
            json!({"realtimeInput":{"audio":{"mimeType":"audio/pcm;rate=16000","data":"AQA="}}}),
        ),
        Frame::Client(json!({"realtimeInput":{"activityEnd":{}}})),
        Frame::ClientClose(None),
    ])
    .await;
    let p = provider(peer.url());
    let s = session();
    let options = ConnectOptions {
        server_vad: false,
        input_sample_rate: 16000,
        ..Default::default()
    };
    p.connect(Arc::clone(&s), &options).await.unwrap();
    p.send_activity_start(&s).await.unwrap();
    p.send_audio(&s, Bytes::from_static(&[1, 0])).await.unwrap();
    p.send_activity_end(&s).await.unwrap();
    p.close().await.unwrap();
    peer.finish().await.unwrap();
}

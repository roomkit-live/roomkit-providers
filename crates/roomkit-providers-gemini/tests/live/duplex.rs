//! Live Interactions WebSocket sessions against a local peer.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use roomkit_providers_client::harness::websocket::Close;
use roomkit_realtime::InjectImageOptions;

const MODEL: &str = "gemini-live-duplex-1";

fn create() -> Value {
    json!({"event_type":"interaction.create","model":MODEL,"store":false,
        "generation_config":{"audio_config":{"input_stream":"audio/pcm;rate=16000"}}})
}

fn created() -> Frame {
    Frame::Server(json!({"event_type":"interaction.created","interaction_id":"int_1"}))
}

fn complete() -> Frame {
    Frame::Client(json!({"event_type":"interaction.complete"}))
}

fn completed() -> Frame {
    Frame::Server(json!({"event_type":"interaction.completed","usage":{"total_audio_seconds":4}}))
}

async fn connect(p: &GeminiLiveProvider) -> Arc<VoiceSession> {
    let s = session();
    p.connect(Arc::clone(&s), &ConnectOptions::default())
        .await
        .unwrap();
    assert_eq!(
        s.provider_session_id.lock().unwrap().as_deref(),
        Some("int_1")
    );
    s
}

#[tokio::test]
async fn handshake_history_tools_and_supported_video_only() {
    let mut request = create();
    request["system_instruction"] = json!("Greet first");
    request["generation_config"]["speech_config"] = json!([{"voice":"Fola"}]);
    request["generation_config"]["thinking_level"] = json!("low");
    request["tools"] = json!([{"type":"function","name":"weather","description":"Forecast",
        "parameters":{"type":"object","properties":{"city":{"type":"string"}}}}]);
    request["input_mode"] = json!("silent");
    request["input"] = json!([
        {"type":"user_input","content":[{"type":"text","text":"Salut"}]},
        {"type":"model_output","content":[{"type":"text","text":"Bonjour"}]}
    ]);
    let peer = WebSocketPeer::serving(vec![
        Frame::Client(request),
        created(),
        Frame::Client(
            json!({"event_type":"input.video.append","mime_type":"image/jpeg","data":"AQI="}),
        ),
        Frame::Client(json!({"event_type":"interaction.update","tools":[]})),
        complete(),
        completed(),
        Frame::ClientClose(None),
    ])
    .await;
    let p = provider_for(peer.url(), "models/gemini-live-duplex-1");
    assert!(p.full_duplex() && p.supports_tools());
    assert!(!p.supports_tool_result_images());
    let s = session();
    let options = ConnectOptions {
        system_prompt: Some("Greet first".into()),
        voice: Some("Fola".into()),
        tools: Some(vec![json!({"name":"weather","description":"Forecast",
            "parameters":{"type":"object","properties":{"city":{"type":"string"}}}})]),
        provider_config: Some(
            [
                (
                    "history".into(),
                    json!([{"role":"user","text":"Salut"},{"role":"assistant","text":"Bonjour"}]),
                ),
                ("thinking_level".into(), json!("LOW")),
            ]
            .into_iter()
            .collect(),
        ),
        ..Default::default()
    };
    p.connect(Arc::clone(&s), &options).await.unwrap();
    let unsent = p
        .inject_text(&s, "Speak now", &InjectTextOptions::default())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(unsent.status, InjectionStatus::NotSent);
    assert!(!unsent.retryable);
    let image = Bytes::from_static(&[1, 2]);
    let mut opts = InjectImageOptions {
        silent: true,
        ..Default::default()
    };
    assert!(p.inject_image(&s, image.clone(), &opts).await.is_err());
    opts.mime_type = "image/jpeg".into();
    opts.prompt = "Look".into();
    assert!(p.inject_image(&s, image.clone(), &opts).await.is_err());
    opts.prompt.clear();
    p.inject_image(&s, image.clone(), &opts).await.unwrap();
    assert!(p.inject_image(&s, image, &opts).await.is_err());
    assert!(
        p.reconfigure(
            Arc::clone(&s),
            &ReconfigureOptions {
                system_prompt: Some("Changed".into()),
                ..Default::default()
            }
        )
        .await
        .is_err()
    );
    p.reconfigure(
        Arc::clone(&s),
        &ReconfigureOptions {
            tools: Some(vec![]),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    p.disconnect(&s).await.unwrap();
    assert_eq!(s.state(), VoiceSessionState::Ended);
    assert_eq!(json!(s.last_usage()), json!({"total_audio_seconds":4}));
    peer.finish().await.unwrap();
}

#[tokio::test]
async fn rejects_unsupported_settings_before_connect() {
    let p = provider_for("ws://127.0.0.1:1".into(), MODEL);
    for (o, reason) in [
        (
            ConnectOptions {
                input_sample_rate: 8000,
                ..Default::default()
            },
            "16000",
        ),
        (
            ConnectOptions {
                output_sample_rate: 16000,
                ..Default::default()
            },
            "24000",
        ),
        (
            ConnectOptions {
                server_vad: false,
                ..Default::default()
            },
            "automatic",
        ),
        (
            ConnectOptions {
                provider_config: Some(
                    [("thinking_level".into(), json!("minimal"))]
                        .into_iter()
                        .collect(),
                ),
                ..Default::default()
            },
            "thinking_level",
        ),
        (
            ConnectOptions {
                tools: Some(vec![json!({"name":"1bad"})]),
                ..Default::default()
            },
            "function name",
        ),
    ] {
        assert!(
            p.connect(session(), &o)
                .await
                .unwrap_err()
                .to_string()
                .contains(reason)
        );
    }
}

fn start(id: &str, source: &str) -> Frame {
    Frame::Server(
        json!({"event_type":"output.transcript.start","transcript_id":id,"source":source}),
    )
}
fn delta(id: &str, text: &str) -> Frame {
    Frame::Server(
        json!({"event_type":"output.transcript.delta","transcript_id":id,"text":text,"transcription_type":"final"}),
    )
}
fn stop(id: &str) -> Frame {
    Frame::Server(json!({"event_type":"output.transcript.stop","transcript_id":id}))
}

#[tokio::test]
async fn audio_and_transcripts_overlap_without_cancelling_a_call() {
    let peer = WebSocketPeer::serving(vec![
        Frame::Client(create()),
        created(),
        Frame::Client(json!({"event_type":"input.audio.append","data":"AQA="})),
        Frame::Server(
            json!({"event_type":"output.audio.start","mime_type":"audio/pcm;rate=24000"}),
        ),
        start("u", "user"),
        Frame::Server(json!({
            "event_type":"output.transcript.delta","transcript_id":"u",
            "text":"Maybe","transcription_type":"interim"
        })),
        delta("u", "Please "),
        Frame::Server(json!({
            "event_type":"function_call","call_id":"f","name":"lookup","arguments":{"id":42}
        })),
        start("m", "model"),
        delta("m", "Sure"),
        Frame::Server(json!({"event_type":"output.audio.append","data":"AgA="})),
        Frame::Server(json!({"event_type":"step.stop"})),
        stop("m"),
        delta("u", "continue."),
        stop("u"),
        Frame::Client(json!({
            "event_type":"function_result","call_id":"f","name":"lookup",
            "result":{"ok":true},"is_error":false
        })),
        complete(),
        completed(),
        Frame::ClientClose(None),
    ])
    .await;
    let p = provider_for(peer.url(), MODEL);
    let (tx, mut events) = mpsc::unbounded_channel();
    let sent = tx.clone();
    p.on_input_preview(Arc::new(move |_, text| {
        sent.send(json!(["preview", text])).unwrap();
    }));
    let sent = tx.clone();
    p.on_transcription(Arc::new(move |_, text, role, done| {
        if done {
            sent.send(json!([role, text])).unwrap();
        }
        Box::pin(async { Ok(()) })
    }));
    let sent = tx.clone();
    p.on_tool_call(Arc::new(move |_, id, name, args| {
        assert!(matches!(
            args,
            roomkit_realtime::RealtimeToolArguments::Object(_)
        ));
        sent.send(json!([id, name])).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let sent = tx.clone();
    p.on_audio(Arc::new(move |_, data| {
        sent.send(json!(data.as_ref())).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let boundary = |name: &'static str| -> roomkit_realtime::RealtimeSpeechStartCallback {
        let tx = tx.clone();
        Arc::new(move |_| {
            tx.send(json!(name)).unwrap();
            Box::pin(async { Ok(()) })
        })
    };
    p.on_speech_start(boundary("speech_start"));
    p.on_speech_end(boundary("speech_end"));
    p.on_response_start(boundary("response_start"));
    p.on_response_end(boundary("response_end"));
    let s = connect(&p).await;
    p.send_audio(&s, Bytes::from_static(&[1, 0])).await.unwrap();
    for expected in [
        json!("speech_start"),
        json!(["preview", "Maybe"]),
        json!(["preview", ""]),
        json!(["f", "lookup"]),
        json!("response_start"),
        json!([2, 0]),
        json!(["assistant", "Sure"]),
        json!("response_end"),
        json!(["user", "Please continue."]),
        json!("speech_end"),
    ] {
        assert_eq!(recv(&mut events).await, expected);
    }
    p.submit_tool_result(&s, "f", r#"{"ok":true}"#)
        .await
        .unwrap();
    p.submit_tool_result(&s, "f", "duplicate").await.unwrap();
    p.disconnect(&s).await.unwrap();
    peer.finish().await.unwrap();
}

#[tokio::test]
async fn reconnects_to_the_same_interaction_and_reports_cumulative_usage() {
    let peer = WebSocketPeer::serving_sockets(vec![
        vec![
            Frame::Client(create()),
            created(),
            Frame::Server(json!({
                "event_type":"interaction.status_update","status":"in_progress",
                "usage":{"total_audio_seconds":2,"total_input_tokens":9}
            })),
            Frame::Server(json!({"event_type":"function_call","call_id":"pending","name":"time"})),
            Frame::Server(json!({"event_type":"interaction.requires_reconnection"})),
            Frame::ServerClose(Close {
                code: 1000,
                reason: String::new(),
            }),
        ],
        vec![
            Frame::Client(json!({"event_type":"interaction.connect","id":"int_1"})),
            Frame::Server(json!({"event_type":"interaction.connected"})),
            Frame::Server(json!({"event_type":"output.audio.append","data":"AwA="})),
            Frame::Client(json!({
                "event_type":"function_result","call_id":"pending","name":"time",
                "result":"noon","is_error":false
            })),
            complete(),
            completed(),
            Frame::ClientClose(None),
        ],
    ])
    .await;
    let p = provider_for(peer.url(), MODEL);
    let (tx, mut events) = mpsc::unbounded_channel();
    let audio = tx.clone();
    p.on_audio(Arc::new(move |_, data| {
        audio.send(json!(data.as_ref())).unwrap();
        Box::pin(async { Ok(()) })
    }));
    p.on_usage(Arc::new(move |_, usage| {
        tx.send(json!(usage)).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let s = connect(&p).await;
    assert_eq!(
        recv(&mut events).await,
        json!({"total_audio_seconds":2,"total_input_tokens":9})
    );
    assert_eq!(recv(&mut events).await, json!([3, 0]));
    assert_eq!(s.state(), VoiceSessionState::Active);
    p.submit_tool_result(&s, "pending", "noon").await.unwrap();
    p.close().await.unwrap();
    assert_eq!(recv(&mut events).await, json!({"total_audio_seconds":4}));
    peer.finish().await.unwrap();
}

#[tokio::test]
async fn silence_maintains_inference_while_an_async_tool_is_pending() {
    let silence = Frame::Client(
        json!({"event_type":"input.audio.append","data":STANDARD.encode([0u8;3200])}),
    );
    let peer = WebSocketPeer::serving(vec![
        Frame::Client(create()),
        created(),
        Frame::Server(json!({"event_type":"function_call","call_id":"slow","name":"weather"})),
        silence,
        Frame::Server(json!({"event_type":"output.audio.append","data":"AgA="})),
        Frame::Client(json!({
            "event_type":"function_result","call_id":"slow","name":"weather",
            "is_error":true,"result":"unavailable"
        })),
        complete(),
        completed(),
        Frame::ClientClose(None),
    ])
    .await;
    let p = provider_for(peer.url(), MODEL);
    let (tx, mut events) = mpsc::unbounded_channel();
    let call = tx.clone();
    p.on_tool_call(Arc::new(move |_, id, _, _| {
        call.send(id).unwrap();
        Box::pin(async { Ok(()) })
    }));
    p.on_audio(Arc::new(move |_, _| {
        tx.send("audio".into()).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let s = connect(&p).await;
    assert_eq!(recv(&mut events).await, "slow");
    tokio::time::pause();
    tokio::time::advance(Duration::from_millis(105)).await;
    tokio::time::resume();
    assert_eq!(recv(&mut events).await, "audio");
    p.submit_tool_error(&s, "slow", "unavailable")
        .await
        .unwrap();
    p.disconnect(&s).await.unwrap();
    peer.finish().await.unwrap();
}

#[tokio::test]
async fn invalid_pcm_ends_the_interaction_and_flushes_final_words() {
    let peer = WebSocketPeer::serving(vec![
        Frame::Client(create()),
        created(),
        start("x", "model"),
        delta("x", "Hi"),
        Frame::Server(json!({"event_type":"output.audio.append","data":"AQ=="})),
        Frame::ClientClose(None),
    ])
    .await;
    let p = provider_for(peer.url(), MODEL);
    let (tx, mut events) = mpsc::unbounded_channel();
    let words = tx.clone();
    p.on_transcription(Arc::new(move |_, text, role, done| {
        if done && role == Assistant {
            words.send(text).unwrap();
        }
        Box::pin(async { Ok(()) })
    }));
    p.on_error(Arc::new(move |_, _, message| tx.send(message).unwrap()));
    let s = connect(&p).await;
    assert_eq!(recv(&mut events).await, "Hi");
    assert!(
        recv(&mut events)
            .await
            .contains("incomplete Gemini Live Duplex PCM16")
    );
    assert_eq!(s.state(), VoiceSessionState::Ended);
    peer.finish().await.unwrap();
}

//! Exercise the actual signed SDK event stream with an in-memory HTTP peer.
use super::*;
use aws_smithy_eventstream::frame::{read_message_from, write_message_to};
use aws_smithy_runtime_api::client::{
    http::{HttpConnector, HttpConnectorFuture, SharedHttpConnector, http_client_fn},
    orchestrator::{HttpRequest, HttpResponse},
};
use aws_smithy_types::{
    body::SdkBody,
    byte_stream::ByteStream,
    event_stream::{Header, HeaderValue, Message},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use http_body::Frame;
use http_body_util::StreamBody;
use roomkit::{
    model::{ChannelId, ParticipantId, RoomId},
    voice::VoiceSessionOptions,
};
use roomkit_realtime::{RealtimeToolArguments, TranscriptionRole};
use serde_json::{Value, json};
use std::{convert::Infallible, sync::Mutex, time::Duration};
use tokio::{sync::mpsc, time::timeout};

fn session() -> Arc<VoiceSession> {
    Arc::new(VoiceSession::new(
        "test".into(),
        RoomId::new("room").unwrap(),
        ParticipantId::new("caller").unwrap(),
        ChannelId::new("voice").unwrap(),
        VoiceSessionOptions::default(),
    ))
}

fn config() -> NovaSonicConfig {
    let mut c = NovaSonicConfig::new("TESTACCESS", "test-secret");
    c.session_token = Some("test-token".into());
    c
}

#[derive(Debug)]
struct Peer {
    requests: mpsc::UnboundedSender<HttpRequest>,
    response: Mutex<Option<HttpResponse>>,
}

impl HttpConnector for Peer {
    fn call(&self, request: HttpRequest) -> HttpConnectorFuture {
        self.requests.send(request).unwrap();
        let response = self.response.lock().unwrap().take().unwrap();
        HttpConnectorFuture::new(async move { Ok(response) })
    }
}

fn provider(response: HttpResponse) -> (NovaSonicProvider, mpsc::UnboundedReceiver<HttpRequest>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let peer = SharedHttpConnector::new(Peer {
        requests: tx,
        response: Mutex::new(Some(response)),
    });
    let mut p = NovaSonicProvider::new(config()).unwrap();
    p.config = p
        .config
        .to_builder()
        .http_client(http_client_fn(move |_, _| peer.clone()))
        .build();
    (p, rx)
}

fn frame(event: &Value) -> Bytes {
    let headers = [
        (":message-type", "event"),
        (":event-type", "chunk"),
        (":content-type", "application/json"),
    ]
    .map(|(k, v)| Header::new(k, HeaderValue::String(v.into())))
    .to_vec();
    let payload = json!({"bytes": STANDARD.encode(json!({"event":event}).to_string())});
    let message = Message::new_from_parts(headers, payload.to_string().into_bytes());
    let mut encoded = Vec::new();
    write_message_to(&message, &mut encoded).unwrap();
    encoded.into()
}

async fn next(input: &mut ByteStream) -> Value {
    let bytes = input.next().await.unwrap().unwrap();
    let signed = read_message_from(bytes).unwrap();
    assert!(
        signed
            .headers()
            .iter()
            .any(|h| h.name().as_str() == ":chunk-signature")
    );
    let inner = read_message_from(signed.payload().as_ref()).unwrap();
    let body: Value = serde_json::from_slice(inner.payload()).unwrap();
    let decoded = STANDARD.decode(body["bytes"].as_str().unwrap()).unwrap();
    let v: Value = serde_json::from_slice(&decoded).unwrap();
    v["event"].clone()
}

async fn setup(request: HttpRequest) -> (ByteStream, Value, Value) {
    assert!(request.uri().contains("bedrock-runtime.us-east-1.amazonaws.com/model/amazon.nova-2-5-sonic/invoke-with-bidirectional-stream"));
    assert_eq!(
        request.headers().get("x-amz-security-token"),
        Some("test-token")
    );
    assert!(
        request
            .headers()
            .get("authorization")
            .unwrap()
            .contains("Credential=TESTACCESS/")
    );
    let mut input = ByteStream::new(request.into_body());
    assert!(next(&mut input).await["sessionStart"].is_object());
    let start = next(&mut input).await;
    let prompt = &start["promptStart"];
    assert_eq!(prompt["audioOutputConfiguration"]["voiceId"], "ambre");
    let spec = &prompt["toolConfiguration"]["tools"][0]["toolSpec"];
    assert_eq!(spec["name"], "lookup");
    assert!(spec["inputSchema"]["json"].is_string());
    assert_eq!(next(&mut input).await["contentStart"]["role"], "SYSTEM");
    assert_eq!(
        next(&mut input).await["textInput"]["content"],
        "Parle français"
    );
    assert!(next(&mut input).await["contentEnd"].is_object());
    let mic = next(&mut input).await;
    let mic = &mic["contentStart"];
    assert_eq!(mic["audioInputConfiguration"]["sampleRateHertz"], 16000);
    (input, prompt.clone(), mic.clone())
}

async fn exchange() {
    let (send, rx) = mpsc::unbounded_channel::<Value>();
    let body = StreamBody::new(futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv()
            .await
            .map(|v| (Ok::<_, Infallible>(Frame::data(frame(&v))), rx))
    }));
    let (p, mut requests) = provider(HttpResponse::new(
        200.try_into().unwrap(),
        SdkBody::from_body_1_x(body),
    ));
    let s = session();
    let (audio, mut received) = mpsc::unbounded_channel();
    p.on_audio(Arc::new(move |_, pcm| {
        audio.send(pcm).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let (calls, mut tools) = mpsc::unbounded_channel();
    p.on_tool_call(Arc::new(move |_, id, name, args| {
        calls.send((id, name, args)).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let options = ConnectOptions {
        voice: Some("ambre".into()),
        system_prompt: Some("Parle français".into()),
        tools: Some(vec![
            json!({"name":"lookup","parameters":{"type":"object"}}),
        ]),
        ..ConnectOptions::default()
    };
    // There is no first response frame until the microphone starts.
    p.connect(Arc::clone(&s), &options).await.unwrap();
    let request = requests.recv().await.unwrap();
    let (mut input, prompt, mic) = setup(request).await;
    assert!(p.send_audio(&s, Bytes::from_static(&[1])).await.is_err());
    p.send_audio(&s, Bytes::from_static(&[1, 0, 2, 0]))
        .await
        .unwrap();
    let audio = next(&mut input).await;
    assert_eq!(audio["audioInput"]["content"], "AQACAA==");
    assert_eq!(audio["audioInput"]["contentName"], mic["contentName"]);
    // Sonic can be quiet for longer than the SDK's stalled download deadline.
    // Microphone silence continues in real time, driven by the paused Tokio clock.
    for _ in 0..250 {
        let quiet = next(&mut input).await;
        assert_eq!(quiet["audioInput"]["contentName"], mic["contentName"]);
    }
    send.send(json!({"audioOutput":{"content":"AwAEAA=="}}))
        .unwrap();
    assert_eq!(received.recv().await.unwrap().as_ref(), &[3, 0, 4, 0]);
    assert!(p.is_responding("test"));
    send.send(json!({"toolUse":{"toolUseId":"t","toolName":"lookup","contentId":"block","content":"{\"n\":1}"}})).unwrap();
    send.send(json!({"contentEnd":{"contentId":"block","stopReason":"TOOL_USE"}}))
        .unwrap();
    let (id, name, args) = tools.recv().await.unwrap();
    assert_eq!(name, "lookup");
    assert!(matches!(args, RealtimeToolArguments::Object(m) if m["n"] == 1));
    p.submit_tool_result(&s, &id, "42").await.unwrap();
    assert_eq!(
        next(&mut input).await["contentStart"]["toolResultInputConfiguration"]["toolUseId"],
        "t"
    );
    assert_eq!(next(&mut input).await["toolResult"]["content"], "42");
    assert!(next(&mut input).await["contentEnd"].is_object());
    p.submit_tool_result(&s, &id, "duplicate").await.unwrap();
    let silent = InjectTextOptions {
        silent: true,
        ..Default::default()
    };
    let result = p
        .inject_text(&s, "context", &silent)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.status, InjectionStatus::NotSent);
    p.inject_text(&s, "Bonjour", &InjectTextOptions::default())
        .await
        .unwrap();
    assert_eq!(next(&mut input).await["contentStart"]["interactive"], true);
    assert_eq!(next(&mut input).await["textInput"]["content"], "Bonjour");
    assert!(next(&mut input).await["contentEnd"].is_object());
    let close = async {
        assert_eq!(
            next(&mut input).await["contentEnd"]["contentName"],
            mic["contentName"]
        );
        assert_eq!(
            next(&mut input).await["promptEnd"]["promptName"],
            prompt["promptName"]
        );
        assert!(next(&mut input).await["sessionEnd"].is_object());
        // Consume the SDK's signed empty frame and then the HTTP body EOF.
        let trailer = read_message_from(input.next().await.unwrap().unwrap()).unwrap();
        assert!(trailer.payload().is_empty());
        assert!(input.next().await.is_none());
        drop(send);
    };
    let (result, ()) = tokio::join!(p.disconnect(&s), close);
    result.unwrap();
}

#[tokio::test(start_paused = true)]
async fn signed_bidirectional_session() {
    timeout(Duration::from_secs(10), exchange()).await.unwrap();
}

#[tokio::test]
async fn rejected_before_activation() {
    let (p, _requests) = provider(HttpResponse::new(
        403.try_into().unwrap(),
        SdkBody::from("test-secret"),
    ));
    let error = p
        .connect(session(), &ConnectOptions::default())
        .await
        .unwrap_err();
    assert!(!error.to_string().contains("test-secret"));
    assert!(!p.is_responding("test"));
}

#[test]
fn configuration_is_private_and_checked_before_connect() {
    let c = config();
    let debug = format!("{c:?} {:?}", NovaSonicProvider::new(c.clone()).unwrap());
    for secret in ["TESTACCESS", "test-secret", "test-token"] {
        assert!(!debug.contains(secret));
    }
    assert!(NovaSonicProvider::new(NovaSonicConfig::new("", "secret")).is_err());
    for o in [
        ConnectOptions {
            server_vad: false,
            ..Default::default()
        },
        ConnectOptions {
            input_sample_rate: 44100,
            ..Default::default()
        },
        ConnectOptions {
            output_sample_rate: 48000,
            ..Default::default()
        },
        ConnectOptions {
            temperature: Some(1.1),
            ..Default::default()
        },
        ConnectOptions {
            tools: Some(vec![json!({"type":"web_search"})]),
            ..Default::default()
        },
    ] {
        assert!(Prompt::start(&o).is_err());
    }
}

fn turn() -> Turn {
    Turn::new(
        Prompt::start(&ConnectOptions::default()).unwrap().0,
        Arc::default(),
    )
}

use TranscriptionRole::{Assistant, User};
use roomkit_providers_client::realtime::{Event, Protocol};

#[test]
fn transcripts_distinguish_predicted_and_spoken_text() {
    let mut turn = turn();
    let s = session();
    let mut send = |event: Value| turn.receive(&s, json!({"event":event})).unwrap();
    let mut events = Vec::new();
    for (role, stage, content) in [
        ("USER", "FINAL", "Salut"),
        ("ASSISTANT", "SPECULATIVE", "Wrong answer"),
        ("ASSISTANT", "FINAL", "Bonjour"),
    ] {
        events.extend(send(
            json!({"contentStart":{"role":role,"type":"TEXT","contentId":"line",
            "additionalModelFields":json!({"generationStage":stage}).to_string()}}),
        ));
        events.extend(send(
            json!({"textOutput":{"contentId":"line","content":content}}),
        ));
        events.extend(send(
            json!({"contentEnd":{"contentId":"line","stopReason":"END_TURN"}}),
        ));
    }
    assert!(matches!(events.as_slice(),[
        Event::Boundary(User,true),Event::Transcript(User,input,true),
        Event::Boundary(User,false),Event::Transcript(Assistant,answer,true)
    ] if input == "Salut" && answer == "Bonjour"));
    let usage = send(json!({"usageEvent":{"totalTokens":500,"details":{"delta":{
        "input":{"speechTokens":2,"textTokens":3},"output":{"speechTokens":4,"textTokens":5}
    }}}}));
    assert!(
        matches!(usage.as_slice(),[Event::Usage(m)] if m["total_tokens"]==14 && m["input_tokens"]==5)
    );
}

#[test]
fn each_spoken_turn_ends_before_the_completion_closes() {
    let mut turn = turn();
    let s = session();
    let mut send = |event: Value| turn.receive(&s, json!({"event":event})).unwrap();
    send(json!({"completionStart":{}}));
    for _ in 0..2 {
        let mut events = Vec::new();
        for event in [
            json!({"userSpeechStart":{}}),
            json!({"userSpeechEnd":{}}),
            json!({"contentStart":{"contentId":"u","type":"TEXT","role":"USER"}}),
            json!({"textOutput":{"contentId":"u","content":"Deux plus trois ?"}}),
            json!({"contentEnd":{"contentId":"u","stopReason":"PARTIAL_TURN"}}),
            json!({"audioOutput":{"content":"AAE="}}),
            json!({"contentEnd":{"contentId":"a","type":"AUDIO","stopReason":"END_TURN"}}),
            json!({"contentStart":{"contentId":"t","type":"TEXT","role":"ASSISTANT"}}),
            json!({"textOutput":{"contentId":"t","content":"Cinq."}}),
            json!({"contentEnd":{"contentId":"t","stopReason":"END_TURN"}}),
        ] {
            events.extend(send(event));
        }
        assert!(matches!(
            events.as_slice(),
            [
                Event::Boundary(User, true),
                Event::Boundary(User, false),
                Event::Transcript(User, _, true),
                Event::Boundary(Assistant, true),
                Event::Audio(_),
                Event::Transcript(Assistant, _, true),
                Event::Boundary(Assistant, false)
            ]
        ));
    }
    assert!(send(json!({"completionEnd":{"stopReason":"END_TURN"}})).is_empty());
}

#[test]
fn barge_in_allows_another_response_in_the_same_completion() {
    let mut turn = turn();
    let s = session();
    let mut send = |event: Value| turn.receive(&s, json!({"event":event})).unwrap();
    let audio = json!({"audioOutput":{"content":"AAE="}});
    send(audio.clone());
    assert!(matches!(
        send(json!({"userSpeechStart":{}})).as_slice(),
        [Event::Boundary(User, true)]
    ));
    let cut = send(json!({"contentEnd":{"stopReason":"INTERRUPTED"}}));
    assert!(matches!(
        cut.as_slice(),
        [Event::Boundary(Assistant, false)]
    ));
    assert!(send(audio.clone()).is_empty());
    assert!(matches!(
        send(json!({"userSpeechEnd":{}})).as_slice(),
        [Event::Boundary(User, false)]
    ));
    assert!(send(json!({"contentStart":{"role":"USER","type":"TEXT","contentId":"u"}})).is_empty());
    assert!(matches!(
        send(audio).as_slice(),
        [Event::Boundary(Assistant, true), Event::Audio(_)]
    ));
}

#[test]
fn interruption_flushes_once_and_discards_trailing_audio() {
    let mut turn = turn();
    let s = session();
    let mut send = |event: Value| turn.receive(&s, json!({"event":event})).unwrap();
    let audio = json!({"audioOutput":{"content":"AAE="}});
    assert!(matches!(
        send(audio.clone()).as_slice(),
        [Event::Boundary(Assistant, true), Event::Audio(_)]
    ));
    send(json!({"toolUse":{"toolUseId":"t","toolName":"a","contentId":"b","content":"{}"}}));
    send(json!({"contentEnd":{"contentId":"b","stopReason":"TOOL_USE"}}));
    let interrupt = send(json!({"textOutput":{"content":"{\"interrupted\": true}"}}));
    assert!(
        matches!(interrupt.as_slice(),[Event::Boundary(User,true),Event::Boundary(Assistant,false),Event::Cancelled(ids)] if ids==&["t"])
    );
    assert!(send(json!({"contentEnd":{"stopReason":"INTERRUPTED"}})).is_empty());
    assert!(send(audio.clone()).is_empty());
    send(json!({"completionStart":{}}));
    assert!(matches!(
        send(audio).as_slice(),
        [
            Event::Boundary(User, false),
            Event::Boundary(Assistant, true),
            Event::Audio(_)
        ]
    ));
    assert!(matches!(
        turn.cut().as_slice(),
        [Event::Boundary(Assistant, false)]
    ));
}

#[test]
fn invalid_output_and_silence() {
    let mut turn = turn();
    let s = session();
    let (duration, silence) = turn.silence().unwrap();
    assert_eq!(duration, Duration::from_millis(32));
    let input = &silence["event"]["audioInput"];
    assert_eq!(
        STANDARD.decode(input["content"].as_str().unwrap()).unwrap(),
        vec![0; 1024]
    );
    for content in ["not base64", "AQ=="] {
        assert!(
            turn.receive(&s, json!({"event":{"audioOutput":{"content":content}}}))
                .is_err()
        );
    }
}

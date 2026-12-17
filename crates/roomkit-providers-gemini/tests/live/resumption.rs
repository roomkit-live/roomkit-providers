//! A call goes on over the sockets Google ends under it.
use super::*;
use roomkit_providers_client::harness::websocket::Close;

const PCM: &[u8] = &[1, 0];

fn complete() -> Frame {
    Frame::Server(json!({"setupComplete":{}}))
}
fn audio() -> Frame {
    Frame::Client(
        json!({"realtimeInput":{"audio":{"mimeType":"audio/pcm;rate=16000","data":"AQA="}}}),
    )
}
fn content(value: &Value) -> Frame {
    Frame::Server(json!({"serverContent":value}))
}
fn handle(name: &str) -> Frame {
    Frame::Server(json!({"sessionResumptionUpdate":{"newHandle":name,"resumable":true}}))
}
fn closing(code: u16) -> Frame {
    Frame::ServerClose(Close {
        code,
        reason: String::new(),
    })
}
/// `setup` with `value` under `field`.
fn with(mut setup: Value, field: &str, value: Value) -> Value {
    let fields = setup.get_mut("setup").unwrap().as_object_mut().unwrap();
    fields.insert(field.into(), value);
    setup
}
fn resuming(name: &str) -> Frame {
    Frame::Client(with(setup(), "sessionResumption", json!({"handle":name})))
}

/// The provider's finished transcripts, reply ends, cancelled calls and errors.
fn observe(p: &GeminiLiveProvider) -> mpsc::UnboundedReceiver<Value> {
    let (tx, events) = mpsc::unbounded_channel();
    let told = tx.clone();
    p.on_transcription(Arc::new(move |_, text, role, done| {
        if done {
            told.send(json!([role, text])).unwrap();
        }
        Box::pin(async { Ok(()) })
    }));
    let told = tx.clone();
    p.on_response_end(Arc::new(move |_| {
        told.send(json!("response_end")).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let told = tx.clone();
    p.on_tool_call_cancelled(Arc::new(move |_, ids| {
        told.send(json!({"cancelled":ids})).unwrap();
        Box::pin(async { Ok(()) })
    }));
    p.on_error(Arc::new(move |_, code, _| {
        tx.send(json!({"error":code})).unwrap();
    }));
    events
}

async fn call(p: &GeminiLiveProvider) -> Arc<VoiceSession> {
    let s = session();
    p.connect(Arc::clone(&s), &ConnectOptions::default())
        .await
        .unwrap();
    s
}

/// Google's notice comes in the middle of a reply: the reply ends, and the
/// session resumes from the handle that holds it.
#[tokio::test]
async fn an_announced_end_waits_for_the_reply_and_its_handle() {
    let peer = WebSocketPeer::serving_sockets(vec![
        vec![
            Frame::Client(setup()),
            complete(),
            handle("before"),
            content(&json!({"outputTranscription":{"text":"Je vous "}})),
            Frame::Server(json!({"goAway":{"timeLeft":"50s"}})),
            content(&json!({"outputTranscription":{"text":"écoute."},"turnComplete":true})),
            handle("after"),
            Frame::ClientClose(None),
        ],
        vec![
            resuming("after"),
            complete(),
            audio(),
            Frame::ClientClose(None),
        ],
    ])
    .await;
    let p = provider(peer.url());
    let mut events = observe(&p);
    let s = call(&p).await;
    assert_eq!(
        recv(&mut events).await,
        json!(["assistant", "Je vous écoute."])
    );
    assert_eq!(recv(&mut events).await, "response_end");
    // The handle closes the first socket: only then can audio reach the second.
    while s.state() == VoiceSessionState::Active {
        tokio::task::yield_now().await;
    }
    p.send_audio(&s, Bytes::from_static(PCM)).await.unwrap();
    while s.state() == VoiceSessionState::Connecting {
        tokio::task::yield_now().await;
    }
    p.disconnect(&s).await.unwrap();
    peer.finish().await.unwrap();
    assert!(events.try_recv().is_err());
}

/// The words heard so far are kept, the reply ends and its call is cancelled.
#[tokio::test]
async fn a_cut_call_keeps_its_words_and_resumes() {
    let peer = WebSocketPeer::serving_sockets(vec![
        vec![
            Frame::Client(setup()),
            complete(),
            handle("kept"),
            content(&json!({"inputTranscription":{"text":"Une phrase"}})),
            content(&json!({"outputTranscription":{"text":"Un début"}})),
            Frame::Server(
                json!({"toolCall":{"functionCalls":[{"name":"lookup","id":"one","args":{}}]}}),
            ),
            Frame::Server(json!({"sessionResumptionUpdate":{"resumable":false}})),
            closing(1001),
        ],
        vec![
            resuming("kept"),
            complete(),
            content(&json!({"outputTranscription":{"text":"Je reprends.","finished":true}})),
            Frame::ClientClose(None),
        ],
    ])
    .await;
    let p = provider(peer.url());
    let mut events = observe(&p);
    let s = call(&p).await;
    for expected in [
        json!(["user", "Une phrase"]),
        json!(["assistant", "Un début"]),
        json!("response_end"),
        json!({"cancelled":["one"]}),
        json!(["assistant", "Je reprends."]),
    ] {
        assert_eq!(recv(&mut events).await, expected);
    }
    assert_eq!(s.state(), VoiceSessionState::Active);
    p.disconnect(&s).await.unwrap();
    peer.finish().await.unwrap();
}

/// A new session is told what was said, in the instructions in force.
#[tokio::test]
async fn a_refused_handle_starts_again_from_what_was_said() {
    let instruction = json!({"parts":[{"text":"Speak English"}]});
    let updated = with(setup(), "systemInstruction", instruction);
    let expired = json!({"handle":"expired"});
    let refused = with(updated.clone(), "sessionResumption", expired);
    let peer = WebSocketPeer::serving_sockets(vec![
        vec![
            Frame::Client(setup()),
            complete(),
            Frame::Client(
                json!({"contextUpdate":{"systemInstruction":{"parts":[{"text":"Speak English"}]}}}),
            ),
            handle("expired"),
            content(&json!({"inputTranscription":{"text":"Hello"}})),
            content(&json!({"outputTranscription":{"text":"Hi."},"turnComplete":true})),
            content(&json!({"inputTranscription":{"text":"One more"}})),
            closing(1001),
        ],
        vec![Frame::Client(refused), closing(1008)],
        vec![
            Frame::Client(updated),
            complete(),
            Frame::Client(json!({"clientContent":{"turns":[
                {"role":"user","parts":[{"text":"Hello"}]},
                {"role":"model","parts":[{"text":"Hi."}]},
                {"role":"user","parts":[{"text":"One more"}]}
            ],"turnComplete":false}})),
            content(&json!({"outputTranscription":{"text":"Go on.","finished":true}})),
            Frame::ClientClose(None),
        ],
    ])
    .await;
    let p = provider(peer.url());
    let mut events = observe(&p);
    let s = call(&p).await;
    p.reconfigure(
        Arc::clone(&s),
        &ReconfigureOptions {
            system_prompt: Some("Speak English".into()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    while recv(&mut events).await != json!(["assistant", "Go on."]) {}
    p.disconnect(&s).await.unwrap();
    peer.finish().await.unwrap();
}

#[tokio::test]
async fn live_1_replays_both_speakers_as_user_context_only_after_a_refused_handle() {
    let setup = setup_for("models/gemini-live-1");
    let refused = with(
        setup.clone(),
        "sessionResumption",
        json!({"handle":"expired"}),
    );
    let peer = WebSocketPeer::serving_sockets(vec![
        vec![
            Frame::Client(setup.clone()),
            complete(),
            handle("expired"),
            content(&json!({"inputTranscription":{"text":"Salut"}})),
            content(&json!({"outputTranscription":{"text":"Bonjour !"},"turnComplete":true})),
            closing(1001),
        ],
        vec![Frame::Client(refused), closing(1008)],
        vec![
            Frame::Client(setup),
            complete(),
            Frame::Client(json!({"clientContent":{"turns":[
                {"role":"user","parts":[{"text":"Salut"}]},
                {"role":"user","parts":[{"text":"[Assistant previously said] Bonjour !"}]}
            ],"turnComplete":false}})),
            content(&json!({"inputTranscription":{"text":"Encore","finished":true}})),
            Frame::ClientClose(None),
        ],
    ])
    .await;
    let p = provider_for(peer.url(), "gemini-live-1");
    let mut events = observe(&p);
    let s = call(&p).await;
    for expected in [
        json!(["user", "Salut"]),
        json!(["assistant", "Bonjour !"]),
        json!("response_end"),
        json!(["user", "Encore"]),
    ] {
        assert_eq!(recv(&mut events).await, expected);
    }
    p.disconnect(&s).await.unwrap();
    peer.finish().await.unwrap();
}

/// A code Google would give again ends the call, its last words told first.
#[tokio::test]
async fn a_refused_session_ends_after_its_last_words() {
    let peer = WebSocketPeer::serving(vec![
        Frame::Client(setup()),
        complete(),
        handle("useless"),
        content(&json!({"inputTranscription":{"text":"Mes derniers mots"}})),
        closing(1011),
    ])
    .await;
    let p = provider(peer.url());
    let mut events = observe(&p);
    let s = call(&p).await;
    assert_eq!(
        recv(&mut events).await,
        json!(["user", "Mes derniers mots"])
    );
    assert_eq!(
        recv(&mut events).await,
        json!({"error":"connection_closed"})
    );
    assert_eq!(s.state(), VoiceSessionState::Ended);
    peer.finish().await.unwrap();
}

/// Between two sockets the microphone is not held up, and what it captured
/// reaches the next one before a text sent after it.
#[tokio::test]
async fn audio_and_text_sent_between_two_sockets_reach_the_next_one_in_order() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let p = provider(format!("ws://{}/bidi", listener.local_addr().unwrap()));
    let accept = async || {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = accept_hdr_async(stream, check_key).await.unwrap();
        ws.next().await.unwrap().unwrap();
        ws
    };
    let setup_complete = || Message::text(r#"{"setupComplete":{}}"#);
    let s = session();
    let options = ConnectOptions::default();
    let (connected, mut first) = tokio::join!(p.connect(Arc::clone(&s), &options), async {
        let mut ws = accept().await;
        ws.send(setup_complete()).await.unwrap();
        ws
    });
    connected.unwrap();
    first.close(None).await.unwrap();
    let mut second = accept().await;
    assert_eq!(s.state(), VoiceSessionState::Connecting);

    for _ in 0..3 {
        p.send_audio(&s, Bytes::from_static(PCM)).await.unwrap();
    }
    let options = InjectTextOptions::default();
    let (sent, received) = tokio::join!(p.inject_text(&s, "Et ceci", &options), async {
        second.send(setup_complete()).await.unwrap();
        let mut received = Vec::new();
        for _ in 0..4 {
            let message = second.next().await.unwrap().unwrap();
            let value: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
            received.push(value.pointer("/realtimeInput/text").cloned());
        }
        received
    });
    assert_eq!(sent.unwrap().unwrap().status, InjectionStatus::Sent);
    assert_eq!(received, [None, None, None, Some(json!("Et ceci"))]);
    assert_eq!(s.state(), VoiceSessionState::Active);
    p.disconnect(&s).await.unwrap();
}

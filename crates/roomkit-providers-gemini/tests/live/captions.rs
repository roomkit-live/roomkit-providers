use super::*;
use tokio_tungstenite::WebSocketStream;

type Peer = WebSocketStream<tokio::net::TcpStream>;

async fn take(peer: &mut Peer) -> Value {
    let frame = timeout(Duration::from_secs(3), peer.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    serde_json::from_str(frame.to_text().unwrap()).unwrap()
}
async fn give(peer: &mut Peer, value: Value) {
    peer.send(Message::text(value.to_string())).await.unwrap();
}

async fn accept(listener: &TcpListener) -> Peer {
    let (stream, _) = timeout(Duration::from_secs(3), listener.accept())
        .await
        .unwrap()
        .unwrap();
    accept_hdr_async(stream, check_key).await.unwrap()
}

#[tokio::test]
async fn transcriber_previews_are_replaceable_and_never_finalize_the_agent_turn() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let mut config = GeminiLiveConfig::new("test-key");
    config.base_url = format!("ws://{}/bidi", listener.local_addr().unwrap());
    config.live_captions = true;
    let p = GeminiLiveProvider::new(config).unwrap();
    let (preview, mut previews) = mpsc::unbounded_channel();
    p.on_input_preview(Arc::new(move |_, text| {
        preview.send(text.to_owned()).unwrap();
    }));
    let (word, mut words) = mpsc::unbounded_channel();
    p.on_transcription(Arc::new(move |_, text, role, done| {
        word.send((role, text, done)).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let (error, mut errors) = mpsc::unbounded_channel();
    p.on_error(Arc::new(move |_, code, _| error.send(code).unwrap()));
    let session = session();
    let opts = ConnectOptions::default();
    let (connected, mut agent) = tokio::join!(p.connect(Arc::clone(&session), &opts), async {
        let mut ws = accept(&listener).await;
        assert_eq!(take(&mut ws).await, setup());
        give(&mut ws, json!({"setupComplete":{}})).await;
        ws
    });
    connected.unwrap();
    p.send_audio(&session, Bytes::from_static(&[2, 0]))
        .await
        .unwrap();
    let audio = take(&mut agent).await;
    let mut captions = accept(&listener).await;
    assert_eq!(
        take(&mut captions).await,
        json!({"setup":{"model":"models/gemini-3.5-transcribe-live",
        "generationConfig":{"responseModalities":["TEXT"]},"inputAudioTranscription":{"mode":"VERBATIM"}}})
    );
    give(&mut captions, json!({"setupComplete":{}})).await;
    assert_eq!(take(&mut captions).await, audio);
    for text in ["la vois", "la voix arrive"] {
        give(
            &mut captions,
            json!({"serverContent":{"interimInputTranscription":{"text":text}}}),
        )
        .await;
        assert_eq!(recv(&mut previews).await, text);
        assert!(words.try_recv().is_err());
    }
    give(
        &mut agent,
        json!({"serverContent":{"inputTranscription":{"text":"La voix arrive.","finished":true}}}),
    )
    .await;
    assert_eq!(recv(&mut previews).await, "");
    assert_eq!(
        recv(&mut words).await,
        (User, "La voix arrive.".into(), true)
    );
    give(
        &mut captions,
        json!({"serverContent":{"interimInputTranscription":{"text":"late guess"}}}),
    )
    .await;
    give(
        &mut captions,
        json!({"serverContent":{"inputTranscription":{"text":"different final"}}}),
    )
    .await;
    give(
        &mut captions,
        json!({"serverContent":{"interimInputTranscription":{"text":"une autre"}}}),
    )
    .await;
    assert_eq!(recv(&mut previews).await, "une autre");
    captions.close(None).await.unwrap();
    assert_eq!(recv(&mut errors).await, "input_captions_unavailable");
    assert_eq!(recv(&mut previews).await, "");
    assert_eq!(session.state(), VoiceSessionState::Active);
    give(
        &mut agent,
        json!({"serverContent":{"inputTranscription":{"text":"Une autre.","finished":true}}}),
    )
    .await;
    assert_eq!(recv(&mut words).await, (User, "Une autre.".into(), true));
    assert!(words.try_recv().is_err());
    p.disconnect(&session).await.unwrap();
}

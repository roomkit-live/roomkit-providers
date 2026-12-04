use super::*;
use roomkit::voice::TtsProvider;
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::{WebSocketStream, accept_async};

async fn peer(model: &str) -> (ElevenLabsTtsProvider, TcpListener) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut config = super::super::ElevenLabsConfig::new("fixture");
    config.stream_input = true;
    config.model_id = model.into();
    let mut provider = ElevenLabsTtsProvider::new(config).unwrap();
    provider.point_at(listener.local_addr().unwrap()).unwrap();
    (provider, listener)
}

async fn read(ws: &mut WebSocketStream<TcpStream>) -> Value {
    let message = ws.try_next().await.unwrap().unwrap();
    serde_json::from_str(message.to_text().unwrap()).unwrap()
}

#[tokio::test]
async fn speech_socket_keeps_fragments_verbatim_and_final_audio_once() {
    let (tts, listener) = peer("eleven_flash_v2_5").await;
    let server = async move {
        let mut ws = accept_async(listener.accept().await.unwrap().0)
            .await
            .unwrap();
        let open = read(&mut ws).await;
        assert_eq!(open["text"], " ");
        assert!(open["voice_settings"].is_object());
        for text in ["Hel", "lo", " there", "!", ""] {
            assert_eq!(read(&mut ws).await, json!({"text":text}));
        }
        ws.send(Message::text(r#"{"audio":"AQI=","isFinal":true}"#))
            .await
            .unwrap();
    };
    let input = stream::iter(["Hel", "lo", " there", "!"].map(|s| Ok(s.to_owned()))).boxed();
    let audio = tts
        .synthesize_stream_input(input, None, None)
        .try_collect::<Vec<_>>();
    let (chunks, ()) = tokio::join!(audio, server);
    let chunks = chunks.unwrap();
    assert_eq!(chunks.len(), 2);
    assert_eq!(chunks[0].data.as_ref(), &[1, 2]);
    assert!(!chunks[0].is_final);
    assert!(chunks[1].is_final && chunks[1].data.is_empty());
}

#[tokio::test]
async fn transport_close_before_final_is_an_error() {
    let (tts, listener) = peer("eleven_v4_turbo").await;
    let server = async move {
        let mut ws = accept_async(listener.accept().await.unwrap().0)
            .await
            .unwrap();
        read(&mut ws).await;
        ws.close(None).await.unwrap();
    };
    let audio = tts
        .synthesize_stream_input(stream::pending().boxed(), None, None)
        .try_collect::<Vec<_>>();
    let (result, ()) = tokio::join!(audio, server);
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("before final audio")
    );
}

#[tokio::test]
async fn input_failure_propagates_without_synthesizing_a_partial_answer_as_final() {
    let (tts, listener) = peer("eleven_v4_turbo").await;
    let input = stream::iter([Err("generation failed".into())]).boxed();
    let server = async move {
        let mut ws = accept_async(listener.accept().await.unwrap().0)
            .await
            .unwrap();
        read(&mut ws).await;
        assert!(!matches!(ws.next().await, Some(Ok(Message::Text(_)))));
    };
    let (result, ()) = tokio::join!(
        tts.synthesize_stream_input(input, None, None)
            .try_collect::<Vec<_>>(),
        server
    );
    assert_eq!(result.unwrap_err().to_string(), "generation failed");
}

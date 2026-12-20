use super::*;
use futures_util::{SinkExt, StreamExt, TryStreamExt, stream};
use tokio::net::TcpListener;
use tokio_tungstenite::accept_async;

fn config() -> InworldSTTConfig {
    InworldSTTConfig::new("opaque-key")
}

#[tokio::test]
async fn handles_interims_final_and_drain_without_double_commit() {
    let peer = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut p = InworldSTTProvider::new(config()).unwrap();
    p.ws = format!("ws://{}/stt", peer.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let mut s = accept_async(peer.accept().await.unwrap().0).await.unwrap();
        let setup: Value =
            serde_json::from_str(s.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(setup["transcribeConfig"]["language"], "fr-CA");
        assert_eq!(setup["audioProtocol"], "BINARY");
        assert!(s.next().await.unwrap().unwrap().is_binary());
        assert_eq!(
            s.next().await.unwrap().unwrap().to_text().unwrap(),
            r#"{"closeStream":{}}"#
        );
        for event in [
            json!({"speechStarted":{}}),
            json!({"transcription":{"transcript":"Bon"}}),
            json!({"speechStopped":{}}),
            json!({"transcription":{"transcript":"Bonjour","isFinal":true}}),
        ] {
            s.send(Message::text(json!({"result":event}).to_string()))
                .await
                .unwrap();
        }
        s.close(None).await.unwrap();
    });
    let mut c = AudioChunk::new(vec![0; 320].into());
    c.is_final = true;
    let items: Vec<_> = p
        .transcribe_stream(stream::iter([Ok(c)]).boxed(), Some("fr-CA"))
        .try_collect()
        .await
        .unwrap();
    assert_eq!(items.len(), 3);
    assert!(items[0].is_speech_start && !items[1].is_final && items[2].is_speech_end);
    assert_eq!(items[2].text, "Bonjour");
    server.await.unwrap();
}
#[tokio::test]
async fn batch_preserves_key_and_audio() {
    use axum::{Json, Router, http::HeaderMap, routing::post};
    let peer = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut p = InworldSTTProvider::new(config()).unwrap();
    p.rest = format!("http://{}/", peer.local_addr().unwrap());
    let app = Router::new().route(
        "/",
        post(|h: HeaderMap, Json(req): Json<Value>| async move {
            assert_eq!(h["authorization"], "Basic opaque-key");
            assert_eq!(
                req["transcribeConfig"]["modelId"],
                "inworld/inworld-stt-1.5"
            );
            assert_eq!(req["audioData"]["content"], "AQI=");
            Json(json!({"transcription":{"transcript":"Hello"}}))
        }),
    );
    let server = tokio::spawn(async move { axum::serve(peer, app).await.unwrap() });
    let result = p
        .transcribe(SttAudio::Chunk(AudioChunk::new(vec![1, 2].into())), None)
        .await
        .unwrap();
    assert_eq!(result.text, "Hello");
    server.abort();
}
#[test]
fn credentials_and_errors_are_private() {
    let mut cfg = config();
    assert!(!format!("{cfg:?}").contains("opaque-key"));
    cfg.end_of_turn_confidence_threshold = Some(f64::NAN);
    assert!(InworldSTTProvider::new(cfg).is_err());
    let p = InworldSTTProvider::new(config()).unwrap();
    let mut s = Session {
        provider: &p,
        language: None,
    };
    let err = s.receive(&json!({"error":"opaque-key"})).unwrap_err();
    assert!(!err.to_string().contains("opaque-key"));
}

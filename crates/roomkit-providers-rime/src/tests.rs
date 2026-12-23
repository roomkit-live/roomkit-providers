use super::*;
use futures_util::{SinkExt, StreamExt, TryStreamExt, stream};
use roomkit::voice::{AudioChunk, SttAudio, SttProvider};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::{accept_async, tungstenite::Message};

async fn peer() -> (TcpListener, RimeSTTProvider) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut cfg = RimeSTTConfig::new("fixture");
    cfg.websocket_url = format!("ws://{}/", listener.local_addr().unwrap());
    (listener, RimeSTTProvider::new(cfg).unwrap())
}

#[tokio::test]
async fn batch_uses_one_stream_and_only_the_final() {
    let (listener, provider) = peer().await;
    let server = tokio::spawn(async move {
        let mut ws = accept_async(listener.accept().await.unwrap().0)
            .await
            .unwrap();
        let start: Value =
            serde_json::from_slice(&ws.next().await.unwrap().unwrap().into_data()).unwrap();
        assert_eq!(start["start"]["language"], "es");
        ws.send(Message::text(r#"{"started":{}}"#)).await.unwrap();
        assert!(
            ws.next()
                .await
                .unwrap()
                .unwrap()
                .to_text()
                .unwrap()
                .contains("audio")
        );
        assert_eq!(
            ws.next().await.unwrap().unwrap().to_text().unwrap(),
            r#"{"end":{}}"#
        );
        for answer in [
            json!({"hypothesis":{"text":"ola"}}),
            json!({"done":{"text":"Hola.","language":{"tag":"es"}}}),
        ] {
            ws.send(Message::text(answer.to_string())).await.unwrap();
        }
    });
    let audio = SttAudio::Chunk(AudioChunk::new(vec![0; 640].into()));
    let result = provider.transcribe(audio, Some("es")).await.unwrap();
    assert_eq!(result.text, "Hola.");
    assert!(result.is_final);
    assert_eq!(result.language.as_deref(), Some("es"));
    server.await.unwrap();
}

#[tokio::test]
async fn a_partial_is_never_final_after_disconnect() {
    let (listener, provider) = peer().await;
    let server = tokio::spawn(async move {
        let mut ws = accept_async(listener.accept().await.unwrap().0)
            .await
            .unwrap();
        ws.next().await.unwrap().unwrap();
        ws.send(Message::text(r#"{"started":{}}"#)).await.unwrap();
        ws.send(Message::text(r#"{"hypothesis":{"text":"Hi"}}"#))
            .await
            .unwrap();
        ws.close(None).await.unwrap();
    });
    let mut results = provider.transcribe_stream(stream::pending().boxed(), None);
    assert!(!results.try_next().await.unwrap().unwrap().is_final);
    assert!(results.try_next().await.is_err());
    server.await.unwrap();
}

#[test]
fn language_options_are_per_utterance() {
    let cfg = RimeSTTConfig::new("fixture");
    assert!(cfg.language_for(Some("fr-CA")).is_ok());
    assert!(cfg.language_for(Some("auto")).is_ok());
    assert!(cfg.language_for(Some("zh-yue")).is_err());
    assert_eq!(cfg.language, "en");
}

#[test]
fn modes_and_limits_are_checked_before_connecting() {
    let mut cfg = RimeSTTConfig::new("fixture");
    for tag in RimeSTTConfig::LANGUAGES {
        assert_eq!(cfg.language_for(Some(tag)).unwrap(), Some(*tag));
    }
    cfg.mode = "tagged".into();
    assert_eq!(cfg.language_for(Some("fr-CA")).unwrap(), Some("fr"));
    assert_eq!(cfg.language_for(Some("auto")).unwrap(), None);
    assert!(cfg.language_for(Some("pt-BR")).is_err());
    cfg.mode = "verbatim".into();
    assert!(cfg.language_for(Some("id")).is_err());
    cfg.context_terms = vec!["é".repeat(512)];
    assert!(cfg.validate().is_ok());
    cfg.context_terms.push("x".into());
    assert!(cfg.validate().is_err());
    cfg.context_terms.clear();
    cfg.timeout_s = f64::NAN;
    assert!(cfg.validate().is_err());
    assert!(!format!("{cfg:?}").contains("fixture"));
}

#[tokio::test]
async fn closing_the_provider_cancels_pending_and_future_utterances() {
    let (_listener, provider) = peer().await;
    let mut pending = provider.transcribe_stream(stream::pending().boxed(), None);
    provider.close().await.unwrap();
    let mut future = provider.transcribe_stream(stream::pending().boxed(), None);
    for stream in [&mut pending, &mut future] {
        let err = stream.try_next().await.unwrap_err();
        assert_eq!(
            err.downcast_ref::<RimeSTTError>().unwrap().kind,
            "cancelled"
        );
    }
}

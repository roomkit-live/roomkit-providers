use super::*;
use futures_util::{SinkExt, StreamExt, TryStreamExt, stream};
use roomkit::voice::{AudioChunk, SttProvider};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::{accept_async, tungstenite::Message};

#[tokio::test]
async fn microphone_failure_follows_the_committed_words() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cfg = AzureMAISTTConfig::new(
        format!("http://{}", listener.local_addr().unwrap()),
        "fixture",
    );
    let provider = AzureMAISTTProvider::new(cfg).unwrap();
    let server = tokio::spawn(async move {
        let mut ws = accept_async(listener.accept().await.unwrap().0)
            .await
            .unwrap();
        ws.send(Message::text(r#"{"type":"session.created"}"#))
            .await
            .unwrap();
        let request: Value =
            serde_json::from_slice(&ws.next().await.unwrap().unwrap().into_data()).unwrap();
        let input = &request["session"]["audio"]["input"];
        assert_eq!(
            input["transcription"],
            json!({"model":"MAI-Transcribe-2-Streaming","language":"fr"})
        );
        assert_eq!(input["format"]["rate"], 24000);
        ws.send(Message::text(r#"{"type":"session.updated"}"#))
            .await
            .unwrap();
        for kind in [
            "input_audio_buffer.append",
            "input_audio_buffer.append",
            "input_audio_buffer.commit",
        ] {
            let message: Value =
                serde_json::from_slice(&ws.next().await.unwrap().unwrap().into_data()).unwrap();
            assert_eq!(message["type"], kind);
        }
        ws.send(Message::text(r#"{"type":"conversation.item.input_audio_transcription.completed","transcript":"Hello!"}"#)).await.unwrap();
    });
    let chunk = AudioChunk {
        sample_rate: 24000,
        ..AudioChunk::new(vec![0; 9600].into())
    };
    let microphone = stream::iter([Ok(chunk), Err("microphone unplugged".into())]).boxed();
    let mut results = provider.transcribe_stream(microphone, Some("fr-CA"));
    let result = results.try_next().await.unwrap().unwrap();
    assert!(result.is_final);
    assert_eq!(result.text, "Hello!");
    assert_eq!(
        results.try_next().await.unwrap_err().to_string(),
        "microphone unplugged"
    );
    server.await.unwrap();
}

#[test]
fn resource_and_language_are_normalized_without_retaining_credentials() {
    let mut config = AzureMAISTTConfig::new(
        "https://res.services.ai.azure.com/mai/v1/realtime?old=query#fragment",
        "private-key",
    );
    config.language = Some("fr-CA".into());
    assert_eq!(
        config.socket_url().unwrap().as_str(),
        "wss://res.services.ai.azure.com/mai/v1/realtime?intent=transcription"
    );
    assert_eq!(config.language_for(None).unwrap(), Some("fr"));
    assert_eq!(config.language_for(Some("zh_CN")).unwrap(), Some("zh"));
    assert!(config.language_for(Some("as")).is_err());
    assert!(!format!("{config:?}").contains("private-key"));
    for url in [
        "http://res.services.ai.azure.com",
        "https://user:pass@res.services.ai.azure.com",
        "https://example.com/another/path",
    ] {
        config.endpoint = url.into();
        assert!(config.socket_url().is_err());
    }
}

#[test]
fn deltas_only_advance_the_prefix_and_partials_replace_the_suffix() {
    let mut transcript = events::Transcript::default();
    let delta = json!({"type":"conversation.item.input_audio_transcription.delta","delta":"Hello"});
    let partial = json!({"type":"conversation.item.input_audio_transcription.intermediate","intermediate":" world"});
    assert!(transcript.accept(&delta).is_none());
    let text = transcript.accept(&partial).unwrap();
    assert_eq!(text.text, "Hello world");
    assert!(!text.is_final);
    assert!(transcript.accept(&partial).is_none());
    let done =
        json!({"type":"conversation.item.input_audio_transcription.completed","transcript":""});
    let final_text = transcript.accept(&done).unwrap();
    assert!(final_text.is_final && final_text.text.is_empty());
}

#[tokio::test]
async fn no_input_or_invalid_audio_does_not_open_a_connection() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let provider = AzureMAISTTProvider::new(AzureMAISTTConfig::new(
        format!("ws://{}", listener.local_addr().unwrap()),
        "fixture",
    ))
    .unwrap();
    let mut empty = provider.transcribe_stream(stream::empty().boxed(), None);
    assert!(empty.try_next().await.unwrap().is_none());
    let invalid = AudioChunk::new(vec![0; 3].into());
    let mut invalid = provider.transcribe_stream(stream::iter([Ok(invalid)]).boxed(), None);
    let error = invalid.try_next().await.unwrap_err();
    assert!(error.is::<AzureMAIInputError>());
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(20), listener.accept())
            .await
            .is_err()
    );
}

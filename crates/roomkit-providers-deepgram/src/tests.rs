use super::*;
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt, TryStreamExt, stream};
use serde_json::json;
use tokio::{
    net::TcpListener,
    sync::mpsc,
    time::{Duration, timeout},
};
use tokio_tungstenite::{
    accept_hdr_async,
    tungstenite::{
        Message,
        handshake::server::{Request, Response},
    },
};

#[tokio::test]
async fn a_partial_arrives_before_input_ends_and_the_final_after_close_stream() {
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = Url::parse(&format!("ws://{}/v1/listen", server.local_addr().unwrap())).unwrap();
    #[expect(
        clippy::result_large_err,
        reason = "tungstenite sets the handshake callback error type"
    )]
    let fake = tokio::spawn(async move {
        let (tcp, _) = server.accept().await.unwrap();
        let mut socket = accept_hdr_async(tcp, |request: &Request, resp: Response| {
            assert_eq!(request.headers()["authorization"], "Token fixture");
            let uri = request.uri().to_string();
            assert!(uri.contains("language=fr"));
            assert!(uri.contains("sample_rate=24000"));
            assert!(uri.contains("diarize_model=latest"));
            assert!(!uri.contains("diarize="));
            Ok(resp)
        })
        .await
        .unwrap();
        assert_eq!(
            socket.next().await.unwrap().unwrap().into_data(),
            &[1, 2][..]
        );
        for (text, final_) in [("bon", false), ("bonjour", true)] {
            if final_ {
                let next = socket.next().await.unwrap().unwrap().into_text().unwrap();
                assert_eq!(
                    serde_json::from_str::<Value>(&next).unwrap(),
                    json!({"type":"CloseStream"})
                );
            }
            let event = json!({"type":"Results", "is_final":final_,
                "channel":{"alternatives":[{"transcript":text, "confidence":0.87, "words":[{"speaker":1,"word":text}]}]}});
            socket.send(Message::text(event.to_string())).await.unwrap();
        }
        socket.close(None).await.unwrap();
    });
    let mut config = DeepgramConfig::new("fixture");
    config.diarize_model = Some("latest".into());
    let mut provider = DeepgramSttProvider::new(config).unwrap();
    provider.streaming_url = url;
    let (tx, rx) = mpsc::channel(1);
    let mut chunk = AudioChunk::new(Bytes::from_static(&[1, 2]));
    chunk.sample_rate = 24_000;
    tx.send(Ok(chunk)).await.unwrap();
    let audio = stream::unfold(rx, |mut rx| async {
        rx.recv().await.map(|chunk| (chunk, rx))
    });
    let mut output = provider.transcribe_stream(audio.boxed(), Some("fr"));
    let partial = timeout(Duration::from_secs(3), output.try_next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(partial.text, "bon");
    assert!(!partial.is_final);
    assert_eq!(partial.segments.len(), 0);
    drop(tx);
    let final_ = timeout(Duration::from_secs(3), output.try_next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(final_.is_final);
    assert_eq!(final_.text, "bonjour");
    assert_eq!(final_.speaker(), Some("1"));
    assert_eq!(final_.language, None);
    assert_eq!(final_.confidence, Some(0.87));
    assert!(output.try_next().await.unwrap().is_none());
    fake.await.unwrap();
}

#[test]
fn results_keep_speaker_runs_and_choose_the_first_language_in_a_tie() {
    let channel = json!({"alternatives":[{"transcript":"Good day", "words":[
        {"word":"Good","speaker":0,"language":"en","start":0,"end":0.5},
        {"word":"day","speaker":"unknown","language":"fr","start":0.6,"end":0.8}]}]});
    let result = transcript::read(&channel, true, false, true).unwrap();
    assert_eq!(result.language.as_deref(), Some("en"));
    assert_eq!(result.words.len(), 2);
    assert_eq!(result.speaker(), None);
    assert_eq!(result.segments[0].speaker.as_deref(), Some("0"));
    assert_eq!(result.segments[0].end_ms, Some(500));
    assert_eq!(result.segments[1].start_ms, Some(600));
    assert!(result.segments[1].speaker.is_none());
}

#[tokio::test]
async fn an_empty_stream_finishes_without_connecting() {
    let provider = DeepgramSttProvider::new(DeepgramConfig::new("fixture")).unwrap();
    let mut out = provider.transcribe_stream(stream::empty().boxed(), None);
    assert!(out.try_next().await.unwrap().is_none());
}

#[tokio::test]
async fn batch_sends_urls_to_the_service_and_pcm_with_its_format() {
    use axum::{Router, extract::Query, http::HeaderMap, routing::post};
    use roomkit::model::AudioContent;
    use std::collections::HashMap;
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = Url::parse(&format!(
        "http://{}/v1/listen",
        server.local_addr().unwrap()
    ))
    .unwrap();
    let service = Router::new().route("/v1/listen", post(
        |Query(q): Query<HashMap<String,String>>, headers: HeaderMap, body: Bytes| async move {
            assert_eq!(headers["authorization"], "Token fixture");
            if q["language"] == "fr" {
                assert_eq!(q["sample_rate"], "16000");
                assert_eq!(q["channels"], "1");
                assert_eq!(body.as_ref(), [1,2]);
            } else {
                assert_eq!(q["language"], "en");
                assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(), json!({"url":"https://example.com/audio.wav"}));
                assert!(!q.contains_key("encoding"));
            }
            axum::Json(json!({"results":{"channels":[{"detected_language":"es","alternatives":[{"transcript":" hello ","confidence":0.9}]}]}}))
        }
    ));
    let handler = tokio::spawn(async move { axum::serve(server, service).await.unwrap() });
    let mut provider = DeepgramSttProvider::new(DeepgramConfig::new("fixture")).unwrap();
    provider.batch_url = url;
    let pcm = SttAudio::Chunk(AudioChunk::new(Bytes::from_static(&[1, 2])));
    let content = SttAudio::Content(AudioContent::new("https://example.com/audio.wav").unwrap());
    for (audio, language) in [(pcm, Some("fr")), (content, None)] {
        let result = provider.transcribe(audio, language).await.unwrap();
        assert_eq!(result.text, "hello");
        assert_eq!(result.language.as_deref(), Some("es"));
        assert!(result.is_final);
    }
    handler.abort();
}

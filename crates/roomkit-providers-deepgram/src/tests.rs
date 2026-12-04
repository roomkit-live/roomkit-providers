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
    assert_stream_drains(false).await;
}

#[tokio::test]
async fn empty_markers_do_not_redefine_the_sample_format() {
    assert_stream_drains(true).await;
}

async fn assert_stream_drains(with_markers: bool) {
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
            assert!(uri.contains("channels=2"));
            assert!(uri.contains("multichannel=false"));
            assert!(uri.contains("mip_opt_out=true"));
            assert!(uri.contains("redact=ssn"));
            assert!(uri.contains("extra=context%3Atest"));
            assert!(!uri.contains("filler_words"));
            assert!(uri.contains("sample_rate=24000"));
            assert!(uri.contains("diarize_model=latest"));
            assert!(!uri.contains("diarize="));
            Ok(resp)
        })
        .await
        .unwrap();
        assert_eq!(
            socket.next().await.unwrap().unwrap().into_data(),
            &[1, 2, 3, 4][..]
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
    config.mip_opt_out = true;
    config.redact = vec!["ssn".into()];
    config.extra = vec!["context:test".into()];
    config.filler_words = true;
    let mut provider = DeepgramSttProvider::new(config).unwrap();
    provider.streaming_url = url;
    let (tx, rx) = mpsc::channel(2);
    if with_markers {
        tx.send(Ok(AudioChunk::new(Bytes::new()))).await.unwrap();
    }
    let mut chunk = AudioChunk::new(Bytes::from_static(&[1, 2, 3, 4]));
    chunk.channels = 2;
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
    if with_markers {
        let mut end = AudioChunk::new(Bytes::new());
        end.is_final = true;
        tx.send(Ok(end)).await.unwrap();
    }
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
            assert_eq!(q["multichannel"], "false");
            assert_eq!(q["mip_opt_out"], "true");
            assert_eq!(q["redact"], "ssn");
            assert_eq!(q["extra"], "context:test");
            assert_eq!(q["filler_words"], "true");
            assert_eq!(q["profanity_filter"], "true");
            if q["language"] == "fr" {
                assert_eq!(q["sample_rate"], "16000");
                assert_eq!(q["channels"], "2");
                assert_eq!(body.as_ref(), [1,2,3,4]);
            } else {
                assert_eq!(q["language"], "en");
                assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(), json!({"url":"https://example.com/audio.wav"}));
                assert!(!q.contains_key("encoding"));
            }
            axum::Json(json!({"results":{"channels":[{"detected_language":"es","alternatives":[{"transcript":" hello ","confidence":0.9}]}]}}))
        }
    ));
    let handler = tokio::spawn(async move { axum::serve(server, service).await.unwrap() });
    let mut config = DeepgramConfig::new("fixture");
    config.mip_opt_out = true;
    config.multichannel = true;
    config.redact = vec!["ssn".into()];
    config.extra = vec!["context:test".into()];
    config.filler_words = true;
    config.profanity_filter = true;
    let mut provider = DeepgramSttProvider::new(config).unwrap();
    provider.batch_url = url;
    let mut stereo = AudioChunk::new(Bytes::from_static(&[1, 2, 3, 4]));
    stereo.channels = 2;
    let pcm = SttAudio::Chunk(stereo);
    let content = SttAudio::Content(AudioContent::new("https://example.com/audio.wav").unwrap());
    for (audio, language) in [(pcm, Some("fr")), (content, None)] {
        let result = provider.transcribe(audio, language).await.unwrap();
        assert_eq!(result.text, "hello");
        assert_eq!(result.language.as_deref(), Some("es"));
        assert!(result.is_final);
    }
    handler.abort();
}

#[tokio::test]
async fn unsupported_audio_fails_before_any_request() {
    use roomkit::voice::{AudioFrame, AudioFrameOptions};

    let mut provider = DeepgramSttProvider::new(DeepgramConfig::new("fixture")).unwrap();
    provider.batch_url = Url::parse("http://127.0.0.1:0").unwrap();
    provider.streaming_url = Url::parse("ws://127.0.0.1:0").unwrap();
    let mut compressed = AudioChunk::new(Bytes::from_static(&[1, 2]));
    compressed.format = "mp3".into();
    let frame = AudioFrame::new(
        Bytes::from_static(&[0; 4]),
        AudioFrameOptions {
            sample_width: 4,
            ..Default::default()
        },
    )
    .unwrap();
    for audio in [SttAudio::Chunk(compressed.clone()), SttAudio::Frame(frame)] {
        let err = provider.transcribe(audio, None).await.unwrap_err();
        assert!(err.to_string().contains("16-bit PCM"), "{err}");
    }
    let mut out = provider.transcribe_stream(stream::iter([Ok(compressed)]).boxed(), None);
    let err = out.try_next().await.unwrap_err();
    assert!(err.to_string().contains("16-bit PCM"), "{err}");
}

#[tokio::test]
async fn a_format_change_ends_the_stream_before_the_second_chunk_is_sent() {
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut provider = DeepgramSttProvider::new(DeepgramConfig::new("fixture")).unwrap();
    provider.streaming_url =
        Url::parse(&format!("ws://{}/v1/listen", server.local_addr().unwrap())).unwrap();
    let fake = tokio::spawn(async move {
        let (tcp, _) = server.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(tcp).await.unwrap();
        assert_eq!(
            socket.next().await.unwrap().unwrap().into_data(),
            &[1, 2][..]
        );
        assert!(!matches!(socket.next().await, Some(Ok(Message::Binary(_)))));
    });
    let first = AudioChunk::new(Bytes::from_static(&[1, 2]));
    let mut second = AudioChunk::new(Bytes::from_static(&[0; 4]));
    second.channels = 2;
    let mut output =
        provider.transcribe_stream(stream::iter([Ok(first), Ok(second)]).boxed(), None);
    let err = timeout(Duration::from_secs(3), output.try_next())
        .await
        .unwrap()
        .unwrap_err();
    assert!(err.to_string().contains("fixed sample format"), "{err}");
    drop(output);
    timeout(Duration::from_secs(3), fake)
        .await
        .unwrap()
        .unwrap();
}

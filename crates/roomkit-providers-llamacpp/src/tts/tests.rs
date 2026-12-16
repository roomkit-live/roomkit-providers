use super::*;
use axum::{
    Json, Router,
    body::{Body, Bytes},
    http::Response,
    routing::post,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::stream;
use roomkit::voice::StreamingTtsAdapter;
use serde_json::{Value, json};
use std::{convert::Infallible, sync::Arc};
use tokio::{net::TcpListener, sync::mpsc};

#[tokio::test]
async fn speaks_before_text_or_audio_ends_and_releases_the_http_body_on_interrupt() {
    tokio::time::timeout(Duration::from_secs(10), interrupt_and_start_next_turn())
        .await
        .expect("live text, playback cancellation and the next turn must all make progress");
}

async fn interrupt_and_start_next_turn() {
    let (calls, mut received) = mpsc::unbounded_channel();
    let route = post(move |Json(body): Json<Value>| {
        let calls = calls.clone();
        async move {
            let (send, rx) = mpsc::channel::<Bytes>(3);
            calls.send((body, send)).unwrap();
            let bytes = stream::unfold(rx, |mut rx| async move {
                rx.recv().await.map(|b| (Ok::<_, Infallible>(b), rx))
            });
            Response::builder()
                .header(
                    "content-type",
                    "audio/pcm;rate=44100;encoding=signed-int;bits=16",
                )
                .body(Body::from_stream(bytes))
                .unwrap()
        }
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(listener, Router::new().route("/v1/audio/speech", route))
            .await
            .unwrap();
    });
    let tts = LlamaCppTtsProvider::new(&base, "test-model").unwrap();
    let tts = StreamingTtsAdapter::new(Arc::new(tts)).unwrap();
    // A sentence approved by the channel is ready even without punctuation.
    let open_text = stream::once(async { Ok("Hello".to_owned()) })
        .chain(stream::pending())
        .boxed();
    let mut audio = tts.synthesize_stream_input(open_text, None, None);
    let peer = async {
        let (call, send) = received.recv().await.unwrap();
        assert_eq!(
            call,
            json!({"model":"test-model","input":"Hello","stream_format":"audio","response_format":"pcm"})
        );
        send.send(Bytes::from_static(&[1])).await.unwrap();
        send.send(Bytes::from_static(&[2])).await.unwrap();
        send
    };
    let (first, send) = tokio::join!(audio.try_next(), peer);
    let first = first.unwrap().unwrap();
    assert_eq!(first.sample_rate, 44_100);
    assert_eq!(first.data.as_ref(), &[1, 2]);
    assert!(!first.is_final);
    drop(audio);
    send.closed().await;
    let next = tts
        .synthesize_stream("Next", Some("reader"), None)
        .try_collect::<Vec<_>>();
    let peer = async {
        let (call, send) = received.recv().await.unwrap();
        assert_eq!(call["input"], "Next");
        assert_eq!(call["voice"], "reader");
        send.send(Bytes::from_static(&[5, 6])).await.unwrap();
    };
    let (frames, ()) = tokio::join!(next, peer);
    let frames = frames.unwrap();
    assert_eq!(frames[0].data.as_ref(), &[5, 6]);
    assert_eq!(frames.len(), 2);
    assert!(frames[1].data.is_empty() && frames[1].is_final);
    assert_eq!(frames[1].sample_rate, 44_100);
    server.abort();
}

#[tokio::test]
async fn rejects_truncated_or_mislabeled_audio() {
    for (kind, body) in [
        ("audio/pcm;rate=44100", vec![1]),
        ("audio/pcm;rate=44100", vec![]),
        ("audio/pcm", vec![1, 2]),
        ("audio/pcm;rate=24000;bits=32", vec![1, 2]),
        ("audio/pcm;rate=48000;channels=2", vec![1, 2]),
        ("application/json", vec![1, 2]),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1/", listener.local_addr().unwrap());
        let route = post(move || async move { ([("content-type", kind)], body) });
        let task = tokio::spawn(async move {
            axum::serve(listener, Router::new().route("/v1/audio/speech", route))
                .await
                .unwrap();
        });
        let tts = LlamaCppTtsProvider::new(&base, "tts").unwrap();
        assert!(tts.synthesize("test", None).await.is_err(), "{kind}");
        task.abort();
    }
}

#[tokio::test]
async fn redirects_with_pcm_are_errors_and_private_base_paths_stay_out_of_diagnostics() {
    use axum::http::StatusCode;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/private-path/v1", listener.local_addr().unwrap());
    let route = post(|| async {
        (
            StatusCode::FOUND,
            [("content-type", "audio/pcm;rate=44100")],
            vec![1u8, 2],
        )
    });
    let task = tokio::spawn(async move {
        axum::serve(
            listener,
            Router::new().route("/private-path/v1/audio/speech", route),
        )
        .await
        .unwrap();
    });
    let tts = LlamaCppTtsProvider::new(&base, "reader").unwrap();
    let err = tts.synthesize("test", None).await.unwrap_err().to_string();
    assert!(err.contains("302"));
    assert!(!err.contains("private-path"));
    assert!(!format!("{tts:?}").contains("private-path"));
    task.abort();
}

#[tokio::test]
async fn one_reference_conditions_the_greeting_and_every_streamed_phrase() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let (tx, mut requests) = mpsc::unbounded_channel();
    let route = post(move |Json(body): Json<Value>| {
        let tx = tx.clone();
        async move {
            tx.send(body).unwrap();
            (
                [("content-type", "audio/pcm;rate=44100")],
                [1_u8, 2].to_vec(),
            )
        }
    });
    let task = tokio::spawn(async move {
        axum::serve(listener, Router::new().route("/v1/audio/speech", route))
            .await
            .unwrap();
    });
    let wav = b"RIFF\x26\x00\x00\x00WAVEfmt \x10\x00\x00\x00\x01\x00\x01\x00\x80\x3e\x00\x00\x00\x7d\x00\x00\x02\x00\x10\x00data\x02\x00\x00\x00\x11\x00";
    let tts = LlamaCppTtsProvider::new(&base, "drama")
        .unwrap()
        .with_speaker_reference(wav, "Hello there.")
        .unwrap();
    tts.synthesize("Welcome.", None).await.unwrap();
    let tts = Arc::new(tts);
    let adapter = StreamingTtsAdapter::new(Arc::<LlamaCppTtsProvider>::clone(&tts)).unwrap();
    let text = stream::iter(["One. Still one.", " ", " Two!"].map(|s| Ok(s.to_owned()))).boxed();
    let chunks = adapter
        .synthesize_stream_input(text, None, None)
        .try_collect::<Vec<_>>()
        .await
        .unwrap();
    assert_eq!(chunks.iter().filter(|chunk| chunk.is_final).count(), 1);
    assert!(chunks.last().unwrap().is_final);
    // Standalone token callers still get phrase assembly.
    let raw = stream::iter(["Th", "ree!"].map(|s| Ok(s.to_owned()))).boxed();
    tts.synthesize_stream_input(raw, None, None)
        .try_collect::<Vec<_>>()
        .await
        .unwrap();
    for phrase in ["Welcome.", "One. Still one.", "Two!", "Three!"] {
        let body = requests.try_recv().unwrap();
        assert_eq!(body["input"].as_str().unwrap().trim(), phrase);
        assert_eq!(body["speaker_ref_b64"], STANDARD.encode(wav));
        assert_eq!(body["speaker_ref_text"], "Hello there.");
        assert!(body.get("voice").is_none());
    }
    assert!(requests.try_recv().is_err());
    assert!(tts.synthesize("Conflict.", Some("reader")).await.is_err());
    assert!(!format!("{tts:?}").contains("Hello there."));
    task.abort();
}

#[test]
fn rejects_empty_or_truncated_reference_data_before_synthesis() {
    for wav in [
        b"RIFF0000WAVEfmt test data".as_slice(),
        b"RIFF\x0c\0\0\0WAVEdata\0\0\0\0",
        b"RIFF\x0c\0\0\0WAVEdata\x10\0\0\0",
    ] {
        let tts = LlamaCppTtsProvider::new("http://localhost:8081/v1", "speech").unwrap();
        assert!(tts.with_speaker_reference(wav, "Reference.").is_err());
    }
}

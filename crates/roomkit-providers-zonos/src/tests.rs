use super::*;
use axum::{
    Json, Router,
    body::{Body, Bytes},
    http::HeaderMap,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use roomkit::voice::StreamingTtsAdapter;
use serde_json::{Value, json};
use std::{convert::Infallible, sync::Arc};
use tokio::{net::TcpListener, sync::mpsc, time::timeout};

const PCM: [(&str, &str); 4] = [
    ("content-type", "audio/pcm"),
    ("x-audio-format", "float32"),
    ("x-audio-channels", "1"),
    ("x-audio-sample-rate", "44100"),
];

async fn server(routes: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/speech/", listener.local_addr().unwrap());
    tokio::spawn(async move {
        axum::serve(listener, Router::new().nest("/speech/v2", routes))
            .await
            .unwrap();
    });
    base
}

#[tokio::test]
async fn catalog_reports_only_the_presets_metadata_and_respects_session() {
    let base_url = server(Router::new().route("/speakers", get(|headers: HeaderMap| async move {
        assert_eq!(headers["authorization"], "Bearer secret");
        assert_eq!(headers["x-tts-session-id"], "private");
        Json(json!({"speakers": [
            {"id":"one","label":"Gaspard fr M 1","scope":"default","original_name":"Gaspard_fr_M_1.mp3","speaker_modes":["reference","embedding"]},
            {"id":"two","label":"Session voice","scope":"session","original_name":"User_fr_M_1.wav"},
            {"id":"three","label":"Imogen en British F 1","scope":"default","original_name":"Imogen_en-British_F_1.wav"}
        ]}))
    }))).await;
    let config = ZonosTtsConfig {
        base_url,
        access_token: Some("secret".into()),
        session_id: Some("private".into()),
        ..Default::default()
    };
    let provider = ZonosTtsProvider::new(config.clone()).unwrap();
    for hidden in ["private", "secret", "/speech/"] {
        assert!(!format!("{provider:?} {config:?}").contains(hidden));
    }
    let voices = provider.list_voices(None, None, None).await.unwrap();
    assert_eq!(voices.len(), 3);
    assert_eq!(voices[1].gender, None);
    assert_eq!(voices[1].language, None);
    assert_eq!(voices[2].language.as_deref(), Some("en"));
    let filtered = provider
        .list_voices(Some("FR"), Some("male"), Some("gasp"))
        .await
        .unwrap();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].id, "one");
    assert_eq!(
        filtered[0].attributes["speaker_modes"],
        "reference,embedding"
    );
}

#[tokio::test]
async fn wav_and_approved_sentences_share_settings_and_send_one_final_marker() {
    let (tx, mut calls) = mpsc::unbounded_channel();
    let base_url = server(Router::new().route(
        "/generate",
        post(
            move |headers: HeaderMap, Json(body): Json<Value>| async move {
                assert_eq!(headers["x-tts-session-id"], "cache");
                tx.send(body).unwrap();
                (PCM, 0.5_f32.to_le_bytes().to_vec())
            },
        ),
    ))
    .await;
    let tts = Arc::new(
        ZonosTtsProvider::new(ZonosTtsConfig {
            base_url,
            voice: Some("one".into()),
            session_id: Some("cache".into()),
            speaker_mode: Some(SpeakerMode::Embedding),
            language: "fr-FR".into(),
            seed: Some(42),
            speaking_rate_bucket: Some(19),
            silence_prefill_frames: Some(0),
            ..Default::default()
        })
        .unwrap(),
    );
    assert!(tts.supports_sentence_synthesis());
    assert!(!tts.supports_streaming_input());
    let clip = tts.synthesize("Bonjour.", None).await.unwrap();
    assert!(clip.url.starts_with("data:audio/wav;base64,UklGR"));
    assert_eq!(clip.transcript.as_deref(), Some("Bonjour."));
    assert_eq!(
        calls.try_recv().unwrap(),
        json!({
            "text":"Bonjour.", "language":"fr_fr", "speaker_embedding_id":"one",
            "speaker_mode":"embedding", "seed":42, "stream":true, "format":"pcm",
            "silence_prefill_frames":0, "condition_buckets":{"speaking_rate":19}
        })
    );
    let adapter = StreamingTtsAdapter::new(tts).unwrap();
    let sentences = stream::iter(["Un.", " ", "Deux."].map(|s| Ok(s.to_owned()))).boxed();
    let frames: Vec<_> = adapter
        .synthesize_stream_input(sentences, Some("two"), None)
        .try_collect()
        .await
        .unwrap();
    assert_eq!(frames.len(), 3);
    assert_eq!(frames.iter().filter(|f| f.is_final).count(), 1);
    assert!(frames[2].is_final && frames[2].data.is_empty());
    for (i, sentence) in ["Un.", "Deux."].into_iter().enumerate() {
        let request = calls.try_recv().unwrap();
        assert_eq!(request["speaker_embedding_id"], "two");
        assert_eq!(request["text"], sentence);
        assert_eq!(frames[i].sample_rate, SAMPLE_RATE);
        assert_eq!(frames[i].format, "pcm_s16le");
        assert_eq!(frames[i].data.as_ref(), &[0, 64]);
    }
}

#[tokio::test]
async fn cancels_an_open_body_when_playback_stops() {
    let (tx, mut calls) = mpsc::unbounded_channel();
    let base_url = server(Router::new().route(
        "/generate",
        post(move || async move {
            let (send, recv) = mpsc::channel::<Bytes>(1);
            send.send(Bytes::copy_from_slice(&0.25_f32.to_le_bytes()))
                .await
                .unwrap();
            tx.send(send).unwrap();
            let stream = stream::unfold(recv, |mut rx| async move {
                rx.recv().await.map(|b| (Ok::<_, Infallible>(b), rx))
            });
            (PCM, Body::from_stream(stream))
        }),
    ))
    .await;
    let tts = ZonosTtsProvider::new(ZonosTtsConfig {
        base_url,
        ..Default::default()
    })
    .unwrap();
    timeout(Duration::from_secs(5), async {
        let mut stream = tts.synthesize_stream("Hi", None, None);
        assert!(!stream.try_next().await.unwrap().unwrap().is_final);
        let sender = calls.recv().await.unwrap();
        drop(stream);
        sender.closed().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn refuses_http_errors_wrong_format_empty_and_truncated_audio() {
    let base_url = server(Router::new().route(
        "/generate",
        post(|Json(body): Json<Value>| async move {
            let response: Response = match body["text"].as_str().unwrap() {
                "refused" => (axum::http::StatusCode::FORBIDDEN, "private").into_response(),
                "wrong" => ([("content-type", "audio/wav")], vec![0_u8; 4]).into_response(),
                "empty" => (PCM, Vec::<u8>::new()).into_response(),
                _ => (PCM, vec![0_u8; 5]).into_response(),
            };
            response
        }),
    ))
    .await;
    let tts = ZonosTtsProvider::new(ZonosTtsConfig {
        base_url,
        ..Default::default()
    })
    .unwrap();
    for text in ["refused", "wrong", "empty", "truncated"] {
        let err = tts.synthesize(text, None).await.unwrap_err();
        assert!(!err.to_string().contains("private"));
    }
}

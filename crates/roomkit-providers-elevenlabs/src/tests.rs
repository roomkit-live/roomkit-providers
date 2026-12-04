//! Exercise the public provider against a loopback HTTP peer.
use super::*;
use axum::{
    Json, Router,
    body::Body,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    convert::Infallible,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{net::TcpListener, sync::Notify, time::timeout};

#[derive(Default, Clone)]
struct Fake {
    bodies: Arc<Mutex<Vec<Value>>>,
    drain: Arc<Notify>,
}
async fn serve(
    routes: Router<Fake>,
    state: Fake,
) -> (ElevenLabsTtsProvider, tokio::task::JoinHandle<()>) {
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = server.local_addr().unwrap();
    let mut config = ElevenLabsConfig::new("fixture");
    config.output_format = "pcm_16000".into();
    let mut provider = ElevenLabsTtsProvider::new(config).unwrap();
    provider.point_at(addr).unwrap();
    let handle = tokio::spawn(async move {
        axum::serve(server, routes.with_state(state)).await.unwrap();
    });
    (provider, handle)
}

#[tokio::test]
async fn a_complete_clip_uses_the_chosen_voice_and_contains_its_text_and_audio() {
    let routes = Router::new().route(
        "/v1/text-to-speech/{voice}",
        post(
            |Path(voice): Path<String>,
             Query(q): Query<HashMap<String, String>>,
             headers: HeaderMap,
             Json(body): Json<Value>| async move {
                assert_eq!(voice, "custom");
                assert_eq!(q["output_format"], "pcm_16000");
                assert_eq!(headers["xi-api-key"], "fixture");
                assert_eq!(body["text"], "Hello there");
                assert_eq!(body["model_id"], "eleven_multilingual_v2");
                assert_eq!(body["voice_settings"]["use_speaker_boost"], true);
                [0, 1, 2, 3].to_vec()
            },
        ),
    );
    let (provider, server) = serve(routes, Fake::default()).await;
    let clip = provider
        .synthesize("Hello there", Some("custom"))
        .await
        .unwrap();
    assert_eq!(clip.url, "data:audio/pcm;base64,AAECAw==");
    assert_eq!(clip.mime_type, "audio/pcm");
    assert_eq!(clip.transcript.as_deref(), Some("Hello there"));
    assert_eq!(clip.duration_seconds, Some(0.8));
    assert!(provider.client.lock().await.is_some());
    provider.close().await.unwrap();
    assert!(provider.client.lock().await.is_none());
    assert_eq!(
        provider
            .synthesize("Hello there", Some("custom"))
            .await
            .unwrap()
            .url,
        clip.url
    );
    server.abort();
}

async fn streaming(
    State(fake): State<Fake>,
    Path(voice): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    assert_eq!(voice, "21m00Tcm4TlvDq8ikWAM");
    fake.bodies.lock().unwrap().push(body);
    let first = stream::once(async { Ok::<_, Infallible>(Bytes::from_static(&[1, 2])) });
    let second = stream::once(async move {
        fake.drain.notified().await;
        Ok(Bytes::from_static(&[3, 4]))
    });
    (
        [("request-id", "a-request")],
        Body::from_stream(first.chain(second)),
    )
        .into_response()
}
fn history() -> TtsContext {
    TtsContext {
        context_id: "session".into(),
        turns: vec![],
        next_turn_id: "first".into(),
    }
}
#[tokio::test]
async fn a_stream_yields_before_eof_and_only_a_drained_generation_can_be_stitched() {
    use roomkit::voice::{ConversationTurn, transcription::TranscriptionRole};
    let fake = Fake::default();
    let (provider, server) = serve(
        Router::new().route("/v1/text-to-speech/{voice}/stream", post(streaming)),
        fake.clone(),
    )
    .await;
    let mut context = history();
    {
        let mut audio = provider.synthesize_stream("first", None, Some(&context));
        let chunk = timeout(Duration::from_secs(2), audio.try_next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(
            (
                chunk.data.as_ref(),
                chunk.format.as_str(),
                chunk.sample_rate,
                chunk.is_final
            ),
            (&[1, 2][..], "pcm_s16le", 16000, false)
        );
        fake.drain.notify_one();
        let last = audio.try_collect::<Vec<_>>().await.unwrap();
        assert_eq!(last[0].data.as_ref(), &[3, 4]);
        assert!(last[1].data.is_empty() && last[1].is_final);
        assert_eq!(last.len(), 2);
    }
    context.turns.push(ConversationTurn::new(
        "first",
        TranscriptionRole::Assistant,
        "agent",
        "first",
    ));
    context.next_turn_id = "second".into();
    {
        let mut cancelled = provider.synthesize_stream("second", None, Some(&context));
        assert!(cancelled.try_next().await.unwrap().is_some());
    }
    assert_eq!(
        fake.bodies.lock().unwrap()[1]["previous_request_ids"],
        json!(["a-request"])
    );
    context.turns.push(ConversationTurn::new(
        "second",
        TranscriptionRole::Assistant,
        "agent",
        "second",
    ));
    context.next_turn_id = "third".into();
    let mut third = provider.synthesize_stream("third", None, Some(&context));
    assert!(third.try_next().await.unwrap().is_some());
    let bodies = fake.bodies.lock().unwrap();
    assert_eq!(bodies[2]["previous_text"], "second");
    assert!(bodies[2].get("previous_request_ids").is_none());
    server.abort();
}

#[tokio::test]
async fn an_http_error_emits_no_audio_or_final_marker() {
    let (provider, server) = serve(
        Router::new().route(
            "/v1/text-to-speech/{voice}/stream",
            post(|| async { StatusCode::UNAUTHORIZED }),
        ),
        Fake::default(),
    )
    .await;
    let mut audio = provider.synthesize_stream("test", None, None);
    let error = audio.try_next().await.unwrap_err().to_string();
    assert!(error.contains("401"));
    assert!(!error.contains("fixture"));
    assert!(audio.try_next().await.unwrap().is_none());
    server.abort();
}

#[tokio::test]
async fn listed_voices_apply_the_roomkit_filters_and_cache_the_account_list() {
    let fake = Fake::default();
    let routes=Router::new().route("/v1/voices",get(|State(fake):State<Fake>| async move {
        fake.bodies.lock().unwrap().push(Value::Null);
        Json(json!({"voices":[{"voice_id":"custom","name":"Claire","description":"Public name","labels":{"description":"Vendor label","language":"fr-CA","gender":"female","tone":"bright"}},{"voice_id":"other","name":"Joe"}]}))
    }));
    let (provider, server) = serve(routes, fake.clone()).await;
    let kept = provider
        .list_voices(Some("fr"), Some("female"), Some("Clai"))
        .await
        .unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].attributes["tone"], "bright");
    assert_eq!(kept[0].attributes["description"], "Vendor label");
    assert_eq!(kept[0].description.as_deref(), Some("Public name"));
    assert_eq!(
        provider.list_voices(None, None, None).await.unwrap().len(),
        2
    );
    assert_eq!(fake.bodies.lock().unwrap().len(), 1);
    assert!(
        ElevenLabsTtsProvider::available_voices()
            .iter()
            .any(|v| v.name.as_deref() == Some("Alice"))
    );
    server.abort();
}

#[tokio::test]
async fn an_empty_request_id_falls_back_to_the_previous_text() {
    use roomkit::voice::{ConversationTurn, transcription::TranscriptionRole};
    let fake = Fake::default();
    let routes = Router::new().route(
        "/v1/text-to-speech/{voice}/stream",
        post(
            |State(fake): State<Fake>, Json(body): Json<Value>| async move {
                fake.bodies.lock().unwrap().push(body);
                ([("request-id", "")], [0_u8, 1].to_vec())
            },
        ),
    );
    let (provider, server) = serve(routes, fake.clone()).await;
    let mut context = history();
    provider
        .synthesize_stream("first", None, Some(&context))
        .try_collect::<Vec<_>>()
        .await
        .unwrap();
    context.turns.push(ConversationTurn::new(
        "first",
        TranscriptionRole::Assistant,
        "agent",
        "first",
    ));
    provider
        .synthesize_stream("next", None, Some(&context))
        .try_collect::<Vec<_>>()
        .await
        .unwrap();
    let bodies = fake.bodies.lock().unwrap();
    assert_eq!(bodies[1]["previous_text"], "first");
    assert!(bodies[1].get("previous_request_ids").is_none());
    server.abort();
}

#[tokio::test]
async fn a_redirect_does_not_replace_the_catalog() {
    let (provider, server) = serve(
        Router::new().route(
            "/v1/voices",
            get(|| async { (StatusCode::FOUND, Json(json!({"voices":[]}))) }),
        ),
        Fake::default(),
    )
    .await;
    assert!(
        provider
            .list_voices(None, None, None)
            .await
            .unwrap_err()
            .to_string()
            .contains("302")
    );
    assert!(provider.voices.get().is_none());
    server.abort();
}

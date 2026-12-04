//! Hold the rest of Claude's answer until audio for its first delta is read.
use super::*;
use axum::{
    Router,
    body::Body,
    extract::{
        WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    routing::{get, post},
};
use futures_util::{StreamExt, TryStreamExt, stream};
use roomkit::voice::TtsProvider;
use serde_json::{Value, json};
use std::{convert::Infallible, time::Duration};
use tokio::{net::TcpListener, sync::Notify, time::timeout};

fn sse(events: &[Value]) -> String {
    events
        .iter()
        .map(|e| format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap()))
        .collect()
}

fn answer(gate: Arc<Notify>) -> Body {
    let start = sse(&[
        json!({"type":"message_start","message":{"type":"message","role":"assistant","model":"local","content":[],"usage":{"input_tokens":1,"output_tokens":0}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hel"}}),
    ]);
    let rest = sse(&[
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"lo there."}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":3}}),
        json!({"type":"message_stop"}),
    ]);
    Body::from_stream(
        stream::once(async { Ok::<_, Infallible>(start) }).chain(stream::once(async move {
            gate.notified().await;
            Ok(rest)
        })),
    )
}

async fn frame(ws: &mut WebSocket) -> Value {
    let Message::Text(text) = ws.recv().await.unwrap().unwrap() else {
        panic!("expected text");
    };
    serde_json::from_str(&text).unwrap()
}

async fn synthesis(mut ws: WebSocket, cut: bool) {
    assert!(frame(&mut ws).await["voices"].is_array());
    assert_eq!(frame(&mut ws).await["inputs"][0]["text"], "Hel");
    ws.send(Message::text(r#"{"audio":"AQI="}"#)).await.unwrap();
    if cut {
        assert!(matches!(
            ws.recv().await,
            None | Some(Err(_) | Ok(Message::Close(_)))
        ));
    } else {
        assert_eq!(frame(&mut ws).await["inputs"][0]["text"], "lo there.");
        assert_eq!(frame(&mut ws).await, json!({"close_socket":true}));
        ws.send(Message::text(r#"{"audio":"AwQ=","is_final":true}"#))
            .await
            .unwrap();
    }
}

async fn run(cut: bool) -> Result<(), ChannelError> {
    let gate = Arc::new(Notify::new());
    let first = Arc::clone(&gate);
    let peer_done = Arc::new(Notify::new());
    let done = Arc::clone(&peer_done);
    let router = Router::new()
        .route(
            "/v1/messages",
            post(move |request: String| async move {
                let request: Value = serde_json::from_str(&request).unwrap();
                assert_eq!(request["stream"], true);
                ([("content-type", "text/event-stream")], answer(first))
            }),
        )
        .route(
            "/v1/text-to-dialogue/stream-input",
            get(move |upgrade: WebSocketUpgrade| async move {
                upgrade.on_upgrade(move |ws| async move {
                    synthesis(ws, cut).await;
                    done.notify_one();
                })
            }),
        );
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let server = tokio::spawn(async move { axum::serve(listener, router).await });
    let mut config = AnthropicConfig::new("fixture", "local");
    config.base_url = Some(format!("http://{address}"));
    let room = Conversation::open(Anthropic::new(config)?).await?;
    let mut config = ElevenLabsConfig::new("fixture");
    config.stream_input = true;
    config.output_format = "pcm_16000".into();
    let mut tts = ElevenLabsTtsProvider::new(config)?;
    tts.point_at(address)?;
    let conversation::VoiceTurn { handle, text } = room.start("Greet me".into()).await?;
    let mut audio = tts.synthesize_stream_input(text, None, None);
    assert_eq!(audio.try_next().await?.unwrap().data.as_ref(), &[1, 2]);
    assert!(!handle.done());
    if cut {
        use roomkit::voice::TranscriptionResult;
        let speech = TranscriptionResult {
            is_final: true,
            is_speech_end: true,
            ..TranscriptionResult::new("Wait")
        };
        let mut turns = DuplexTurns::new(stream::iter([Ok(speech)]).boxed());
        let (_echo, reference) = tokio::sync::watch::channel("Hel".to_owned());
        assert!(playback::listen(&mut turns, reference, || true, std::future::pending()).await?);
        drop(audio);
        let result = handle.cancel(roomkit::CancelOptions::default()).await?;
        assert!(handle.done());
        let partial = room.spoken(result)?.ok_or("missing interrupted answer")?;
        assert!(
            matches!(&partial.content, roomkit::model::EventContent::Text(t) if t.body == "Hel")
        );
        assert_eq!(turns.next_turn().await?.as_deref(), Some("Wait"));
    } else {
        gate.notify_one();
        assert_eq!(audio.try_next().await?.unwrap().data.as_ref(), &[3, 4]);
        assert!(audio.try_next().await?.unwrap().is_final);
        assert!(audio.try_next().await?.is_none());
        assert!(
            matches!(room.answer(&handle).await?.content, roomkit::model::EventContent::Text(t) if t.body == "Hello there.")
        );
    }
    peer_done.notified().await;
    room.close().await?;
    server.abort();
    Ok(())
}

#[tokio::test]
async fn first_audio_arrives_while_the_model_is_waiting_to_finish() {
    timeout(Duration::from_secs(5), run(false))
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn cutting_first_audio_closes_the_socket_and_the_pending_generation() {
    timeout(Duration::from_secs(5), run(true))
        .await
        .unwrap()
        .unwrap();
}

//! Hold Claude's second delta until the first reaches TTS, then hold its last until audio plays.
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
use roomkit::model::ChannelType;
use roomkit::voice::{TranscriptionResult, TtsProvider};
use roomkit_providers_anthropic::{Anthropic, AnthropicConfig};
use serde_json::{Value, json};
use std::{convert::Infallible, time::Duration};
use tokio::{net::TcpListener, sync::Notify, time::timeout};

fn sse(events: &[Value]) -> String {
    use std::fmt::Write;
    let mut body = String::new();
    for event in events {
        let kind = event["type"].as_str().unwrap();
        write!(body, "event: {kind}\ndata: {event}\n\n").unwrap();
    }
    body
}

const MORE: &str = "lo there, I can help with your question today";
const SPOKEN: &str = "Hello there, I can help with your question today";

#[derive(Default)]
struct Gates {
    synthesis_open: Notify,
    first_text: Notify,
    first_audio: Notify,
}

fn answer(gates: Arc<Gates>) -> Body {
    let start = sse(&[
        json!({"type":"message_start","message":{"type":"message","role":"assistant","model":"local","content":[],"usage":{"input_tokens":1,"output_tokens":0}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hel"}}),
    ]);
    let middle = sse(&[
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":MORE}}),
    ]);
    let rest = sse(&[
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"."}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":3}}),
        json!({"type":"message_stop"}),
    ]);
    let first = Arc::clone(&gates);
    let opening = Arc::clone(&gates);
    Body::from_stream(
        stream::once(async move {
            opening.synthesis_open.notified().await;
            Ok::<_, Infallible>(start)
        })
        .chain(stream::once(async move {
            first.first_text.notified().await;
            Ok(middle)
        }))
        .chain(stream::once(async move {
            gates.first_audio.notified().await;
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

async fn synthesis(mut ws: WebSocket, cut: bool, gates: &Gates) {
    assert!(frame(&mut ws).await["voices"].is_array());
    gates.synthesis_open.notify_one();
    assert_eq!(frame(&mut ws).await["inputs"][0]["text"], "Hel");
    gates.first_text.notify_one();
    assert_eq!(frame(&mut ws).await["inputs"][0]["text"], MORE);
    ws.send(Message::text(r#"{"audio":"AQI="}"#)).await.unwrap();
    if cut {
        assert!(matches!(
            ws.recv().await,
            None | Some(Err(_) | Ok(Message::Close(_)))
        ));
    } else {
        assert_eq!(frame(&mut ws).await["inputs"][0]["text"], ".");
        assert_eq!(frame(&mut ws).await, json!({"close_socket":true}));
        ws.send(Message::text(r#"{"audio":"AwQ=","is_final":true}"#))
            .await
            .unwrap();
    }
}

async fn run(cut: bool) -> Result<(), ChannelError> {
    let gates = Arc::new(Gates::default());
    let model = Arc::clone(&gates);
    let speaker = Arc::clone(&gates);
    let peer_done = Arc::new(Notify::new());
    let done = Arc::clone(&peer_done);
    let router = Router::new()
        .route(
            "/v1/messages",
            post(move |request: String| async move {
                let request: Value = serde_json::from_str(&request).unwrap();
                assert_eq!(request["stream"], true);
                assert_eq!(request["model"], "claude-haiku-5-5");
                assert_eq!(request["output_config"]["effort"], "low");
                ([("content-type", "text/event-stream")], answer(model))
            }),
        )
        .route(
            "/v1/text-to-dialogue/stream-input",
            get(move |upgrade: WebSocketUpgrade| async move {
                upgrade.on_upgrade(move |ws| async move {
                    synthesis(ws, cut, &speaker).await;
                    done.notify_one();
                })
            }),
        );
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let server = tokio::spawn(async move { axum::serve(listener, router).await });
    let mut config = AnthropicConfig::new("fixture", DEFAULT_MODEL);
    config.base_url = Some(format!("http://{address}"));
    let room = Conversation::open(
        Assistant::Fixed(Anthropic::new(config)?, None),
        ChannelType::VOICE,
    )
    .await?;
    let mut config = ElevenLabsConfig::new("fixture");
    config.stream_input = true;
    config.output_format = "pcm_16000".into();
    let mut tts = ElevenLabsTtsProvider::new(config)?;
    tts.point_at(address)?;
    let timing = Arc::new(ReplyTiming::new());
    let conversation::VoiceTurn { handle, text, .. } =
        room.start("Greet me".into(), Arc::clone(&timing)).await?;
    if cut {
        let mut audio = tts.synthesize_stream_input(text, None, None);
        assert_eq!(audio.try_next().await?.unwrap().data.as_ref(), &[1, 2]);
        assert!(!handle.done());
        let speech = TranscriptionResult {
            is_final: true,
            is_speech_end: true,
            ..TranscriptionResult::new("Wait")
        };
        let mut turns = DuplexTurns::new(stream::iter([Ok(speech)]).boxed());
        let (_echo, reference) = tokio::sync::watch::channel(SPOKEN.to_owned());
        assert!(playback::listen(&mut turns, reference, || true, std::future::pending()).await?);
        drop(audio);
        let result = handle.cancel(roomkit::CancelOptions::default()).await?;
        assert!(handle.done());
        let partial = room.spoken(result)?.ok_or("missing interrupted answer")?;
        assert!(
            matches!(&partial.content, roomkit::model::EventContent::Text(t) if t.body == SPOKEN)
        );
        assert_eq!(turns.next_turn().await?.as_deref(), Some("Wait"));
        peer_done.notified().await;
    } else {
        let ongoing = &handle;
        playback::deliver(&room, &handle, text, |text| {
            let audio = tts.synthesize_stream_input(text, None, None);
            playback::render(audio, &timing, |mut pcm| async move {
                assert_eq!(pcm.recv().await.unwrap().data.as_ref(), &[1, 2]);
                assert!(!ongoing.done());
                gates.first_audio.notify_one();
                // The speaker still holds its first block. Wait for the peer to
                // receive the last text and close before requesting any more PCM.
                peer_done.notified().await;
                assert_eq!(pcm.recv().await.unwrap().data.as_ref(), &[3, 4]);
                assert!(pcm.recv().await.unwrap().is_final);
                assert!(pcm.recv().await.is_none());
                Ok(())
            })
        })
        .await?;
        assert!(
            matches!(room.spoken(handle.wait().await?)?.expect("spoken reply").content, roomkit::model::EventContent::Text(t) if t.body == format!("{SPOKEN}."))
        );
    }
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

//! Claude splits a word across deltas. Hold the next sentence until ElevenLabs
//! receives the first, then hold the last sentence until audio plays.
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
use futures_util::stream::BoxStream;
use futures_util::{StreamExt, TryStreamExt, stream};
use roomkit::model::{ChannelId, EventContent, ParticipantId, RoomId};
use roomkit::voice::TranscriptionResult;
use roomkit::voice::{
    AudioChunk, SttAudio, SttProvider, VoiceAudio, VoiceBackend, VoiceFuture, VoiceSession,
    VoiceSessionOptions,
};
use roomkit::{
    AttachChannelOptions, CreateRoomOptions, GetTimelineOptions, RoomKit, RoomKitOptions,
    VoiceChannel, VoiceChannelOptions, framework_aware,
};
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

const FIRST: &str = "Hello there, I can help with your question today.";
const SECOND: &str = "Which part should we work on?";
const LAST: &str = "I'm ready.";

#[derive(Default)]
struct Gates {
    rendered: Notify,
    first_text: Notify,
    first_audio: Notify,
}

fn answer(gates: Arc<Gates>) -> Body {
    let (lead, tail) = FIRST.split_at(3);
    let start = sse(&[
        json!({"type":"message_start","message":{"type":"message","role":"assistant","model":"local","content":[],"usage":{"input_tokens":1,"output_tokens":0}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":lead}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":format!("{tail} ")}}),
    ]);
    let middle = sse(&[
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":format!("{SECOND} ")}}),
    ]);
    let rest = sse(&[
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":LAST}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":3}}),
        json!({"type":"message_stop"}),
    ]);
    let first = Arc::clone(&gates);

    Body::from_stream(
        stream::once(async move { Ok::<_, Infallible>(start) })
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

    assert_eq!(frame(&mut ws).await["inputs"][0]["text"], FIRST);
    gates.first_text.notify_one();
    assert_eq!(
        frame(&mut ws).await["inputs"][0]["text"],
        format!(" {SECOND}")
    );
    ws.send(Message::text(r#"{"audio":"AQI="}"#)).await.unwrap();
    if cut {
        assert!(matches!(
            ws.recv().await,
            None | Some(Err(_) | Ok(Message::Close(_)))
        ));
    } else {
        assert_eq!(
            frame(&mut ws).await["inputs"][0]["text"],
            format!(" {LAST}")
        );
        assert_eq!(frame(&mut ws).await, json!({"close_socket":true}));
        ws.send(Message::text(r#"{"audio":"AwQ=","is_final":true}"#))
            .await
            .unwrap();
    }
}

struct Recognizer;
impl SttProvider for Recognizer {
    fn supports_streaming(&self) -> bool {
        true
    }
    fn supports_speech_end(&self) -> bool {
        true
    }
    fn keeps_stream_across_turns(&self) -> bool {
        true
    }
    fn transcribe<'a>(
        &'a self,
        _: SttAudio,
        _: Option<&'a str>,
    ) -> VoiceFuture<'a, TranscriptionResult> {
        unreachable!()
    }
    fn transcribe_stream<'a>(
        &'a self,
        audio: BoxStream<'a, Result<AudioChunk, ChannelError>>,
        _: Option<&'a str>,
    ) -> BoxStream<'a, Result<TranscriptionResult, ChannelError>> {
        audio
            .map_ok(|chunk| {
                if chunk.data.as_ref() == [1] {
                    TranscriptionResult {
                        is_speech_end: true,
                        ..TranscriptionResult::new("Greet me")
                    }
                } else {
                    TranscriptionResult {
                        is_final: false,
                        is_speech_start: true,
                        ..TranscriptionResult::new("")
                    }
                }
            })
            .boxed()
    }
}
struct Speaker {
    gates: Arc<Gates>,
    cut: bool,
    heard: bool,
    samples: std::sync::atomic::AtomicU64,
}
impl VoiceBackend for Speaker {
    fn name(&self) -> &'static str {
        "speaker"
    }
    fn rendered_audio(&self, _: &VoiceSession) -> Option<Duration> {
        Some(Duration::from_millis(
            self.samples.load(std::sync::atomic::Ordering::Relaxed),
        ))
    }
    fn disconnect<'a>(&'a self, _: &'a VoiceSession) -> VoiceFuture<'a> {
        Box::pin(async { Ok(()) })
    }
    fn send_audio<'a>(&'a self, _: &'a VoiceSession, audio: VoiceAudio<'a>) -> VoiceFuture<'a> {
        Box::pin(async move {
            let VoiceAudio::Stream(mut pcm) = audio else {
                return Err("expected streamed PCM".into());
            };
            let first = pcm.try_next().await?.ok_or("missing first audio")?;
            assert_eq!(first.data.as_ref(), &[1, 2]);
            if self.heard {
                self.samples
                    .store(120, std::sync::atomic::Ordering::Relaxed);
            }
            self.gates.rendered.notify_one();
            if self.cut {
                std::future::pending::<()>().await;
            } else {
                self.gates.first_audio.notify_one();
                assert_eq!(pcm.try_next().await?.unwrap().data.as_ref(), &[3, 4]);
                while pcm.try_next().await?.is_some() {}
            }
            Ok(())
        })
    }
}

fn provider_routes(gates: &Arc<Gates>, done: Arc<Notify>, cut: bool) -> Router {
    let model = Arc::clone(gates);
    let speaker = Arc::clone(gates);
    Router::new()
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
        )
}

async fn run(cut: bool, heard: bool) -> Result<(), ChannelError> {
    let gates = Arc::new(Gates::default());
    let peer_done = Arc::new(Notify::new());
    let router = provider_routes(&gates, Arc::clone(&peer_done), cut);
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let server = tokio::spawn(async move { axum::serve(listener, router).await });
    let mut config = AnthropicConfig::new("fixture", DEFAULT_MODEL);
    config.base_url = Some(format!("http://{address}"));
    let kit = RoomKit::new(RoomKitOptions::default());
    let room = RoomId::new("voice")?;
    let id = ChannelId::new("mic")?;
    let ai = ChannelId::new("assistant")?;
    Assistant::Fixed(Anthropic::new(config)?, None).register(&kit, &ai)?;
    let mut config = ElevenLabsConfig::new("fixture");
    config.stream_input = true;
    config.output_format = "pcm_16000".into();
    let mut tts = ElevenLabsTtsProvider::new(config)?;
    tts.point_at(address)?;
    let voice = VoiceChannel::new(
        id.clone(),
        VoiceChannelOptions {
            stt: Some(Arc::new(Recognizer)),
            tts: Some(Arc::new(tts)),
            backend: Some(Arc::new(Speaker {
                gates: Arc::clone(&gates),
                cut,
                heard,
                samples: std::sync::atomic::AtomicU64::new(0),
            })),
            // These cases cut the answer at 120 ms or before it renders: below
            // the default 200 ms an immediate interruption lets it play on.
            barge_in_threshold_ms: 0,
            ..Default::default()
        },
    )?;
    kit.register_channel(framework_aware(voice.clone()))?;
    kit.create_room(CreateRoomOptions {
        room_id: Some(room.clone()),
        ..Default::default()
    })
    .await?;
    kit.attach_channel(&room, &ai, AttachChannelOptions::default())
        .await?;
    let binding = kit
        .attach_channel(&room, &id, AttachChannelOptions::default())
        .await?;
    let session = Arc::new(VoiceSession::new(
        "mic".into(),
        room.clone(),
        ParticipantId::new("speaker")?,
        id,
        VoiceSessionOptions::default(),
    ));
    let input = voice.bind_session(session, &room, binding)?;
    input.feed_audio(AudioChunk::new(vec![1].into())).await?;
    gates.rendered.notified().await;
    if cut {
        input.feed_audio(AudioChunk::new(vec![2].into())).await?;
    }
    peer_done.notified().await;
    input.finish_input();
    input.wait().await?;
    let events = kit
        .get_timeline(&room, GetTimelineOptions::default())
        .await?;
    let answer = events
        .iter()
        .find(|e| e.source.channel_id == ai)
        .ok_or("expected an answer in the room")?;
    let expected = if cut {
        format!("{FIRST} {SECOND} ")
    } else {
        format!("{FIRST} {SECOND} {LAST}")
    };
    assert!(matches!(&answer.content, EventContent::Text(t) if t.body==expected));
    if cut && heard {
        let internal = &events;
        assert!(
            internal
                .iter()
                .any(|e| e.metadata.get("played_ms") == Some(&json!(120)))
        );
    } else if cut {
        assert_eq!(
            answer.metadata.get("cancellation_reason"),
            Some(&json!(roomkit::SUPERSEDED))
        );
    }
    kit.close().await?;
    server.abort();
    Ok(())
}

#[tokio::test]
async fn first_audio_arrives_while_the_model_is_waiting_to_finish() {
    timeout(Duration::from_secs(5), run(false, true))
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn cutting_first_audio_closes_the_socket_and_the_pending_generation() {
    timeout(Duration::from_secs(5), run(true, true))
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn an_answer_cut_before_the_speaker_renders_is_superseded() {
    timeout(Duration::from_secs(5), run(true, false))
        .await
        .unwrap()
        .unwrap();
}

use super::*;
use axum::{Json, Router, body::Bytes, http::HeaderMap, routing::post};
use futures_util::SinkExt;
use std::fmt::Write;
use tokio::net::TcpListener;
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message;

async fn peer(route: Router) -> (String, tokio::task::JoinHandle<()>) {
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", server.local_addr().unwrap());
    (
        url,
        tokio::spawn(async move { axum::serve(server, route).await.unwrap() }),
    )
}
#[tokio::test]
async fn file_uses_wave_and_language_hint() {
    let route = Router::new().route(
        "/",
        post(|h: HeaderMap, b: Bytes| async move {
            assert_eq!(h["authorization"], "Bearer fixture");
            let form = String::from_utf8_lossy(&b);
            for value in [
                "audio/wav",
                "RIFF",
                "voxtral-small-transcribe-3",
                "\r\nfr\r\n",
                "RoomKit",
            ] {
                assert!(form.contains(value));
            }
            Json(json!({"text":"Salut"}))
        }),
    );
    let mut config = VoxtralSTTConfig::new("fixture");
    config.model = "voxtral-small-transcribe-3".into();
    config.context_bias.push("RoomKit".into());
    let mut p = VoxtralSTTProvider::new(config).unwrap();
    let (url, task) = peer(route).await;
    p.rest = url;
    let r = p
        .transcribe(
            SttAudio::Chunk(AudioChunk::new(vec![0, 1].into())),
            Some("fr-CA"),
        )
        .await
        .unwrap();
    assert!(r.is_final);
    assert_eq!(r.text, "Salut");
    task.abort();
}
#[tokio::test]
async fn realtime_handshake_deltas_and_final_text() {
    let peer = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut p = VoxtralSTTProvider::new(VoxtralSTTConfig::new("fixture")).unwrap();
    p.ws = format!("ws://{}/", peer.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let mut ws = accept_async(peer.accept().await.unwrap().0).await.unwrap();
        ws.send(Message::text(r#"{"type":"session.created"}"#))
            .await
            .unwrap();
        let cfg: Value =
            serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(cfg["session"]["audio_format"]["encoding"], "pcm_s16le");
        ws.send(Message::text(r#"{"type":"session.updated"}"#))
            .await
            .unwrap();
        for kind in ["input_audio.append", "input_audio.end"] {
            let frame: Value =
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(frame["type"], kind);
        }
        for (kind, text) in [
            ("transcription.text.delta", "Bon"),
            ("transcription.text.delta", "jour"),
            ("transcription.done", "Bonjour !"),
        ] {
            ws.send(Message::text(json!({"type":kind,"text":text}).to_string()))
                .await
                .unwrap();
        }
    });
    let input = stream::iter([Ok(AudioChunk::new(vec![0; 320].into()))]).boxed();
    let r: Vec<_> = p
        .transcribe_stream(input, None)
        .try_collect()
        .await
        .unwrap();
    assert_eq!(r.len(), 3);
    assert_eq!(r[1].text, "Bonjour");
    assert!(!r[1].is_final && r[2].is_final);
    assert_eq!(r[2].text, "Bonjour !");
    server.await.unwrap();
}
#[tokio::test]
async fn renders_split_float_samples_and_rejects_early_eof() {
    let route = Router::new().route(
        "/",
        post(|Json(body): Json<Value>| async move {
            assert_eq!(body["model"], "voxtral-mini-tts-3");
            assert_eq!(body["voice_id"], "voice_592");
            let mut output = String::new();
            for data in [1.0_f32.to_le_bytes(), (-1.0_f32).to_le_bytes()]
                .concat()
                .chunks(3)
            {
                let v = json!({"type":"speech.audio.delta","audio_data":STANDARD.encode(data)});
                write!(output, "data: {v}\r\n\r\n").unwrap();
            }
            if body["input"] == "OK" {
                output.push_str("data: {\"type\":\"speech.audio.done\"}\n\n");
            }
            output
        }),
    );
    let mut p = VoxtralTTSProvider::new(VoxtralTTSConfig::new("fixture")).unwrap();
    let (url, task) = peer(route).await;
    p.rest = url;
    let items: Vec<_> = p
        .synthesize_stream("OK", Some("voice_592"), None)
        .try_collect()
        .await
        .unwrap();
    assert!(items.last().unwrap().is_final);
    assert_eq!(
        items
            .iter()
            .flat_map(|c| c.data.iter().copied())
            .collect::<Vec<_>>(),
        [255, 127, 1, 128]
    );
    assert!(p.synthesize("truncated", Some("voice_592")).await.is_err());
    task.abort();
}

#[tokio::test]
async fn file_retains_speakers_languages_and_timing() {
    let route = Router::new().route(
        "/",
        post(|body: Bytes| async move {
            let form = String::from_utf8_lossy(&body);
            for item in [
                "name=\"diarize\"",
                "name=\"timestamp_granularities\"",
                "segment",
                "name=\"speaker_references\"",
                r#"{"Alice":"AQID"}"#,
            ] {
                assert!(form.contains(item), "{item}");
            }
            assert_eq!(form.matches("name=\"languages\"").count(), 2);
            Json(json!({"language":"fr","text":"Bonjour Alice !","segments":[
                {"speaker_id":"speaker_1","start":0.1,"end":1,"text":" Bonjour"},
                {"speaker_id":"speaker_1","start":1,"end":1.2,"text":" Alice"},
                {"speaker_id":"Alice","start":0.8,"end":1.4,"text":"!"}
            ]}))
        }),
    );
    let mut cfg = VoxtralSTTConfig::new("fixture");
    cfg.turn_detection = None;
    cfg.diarize = true;
    cfg.languages = vec!["fr-CA".into(), "en".into()];
    cfg.speaker_references.insert("Alice".into(), vec![1, 2, 3]);
    let mut p = VoxtralSTTProvider::new(cfg).unwrap();
    let (url, task) = peer(route).await;
    p.rest = url;
    let r = p
        .transcribe(SttAudio::Chunk(AudioChunk::new(vec![0; 320].into())), None)
        .await
        .unwrap();
    assert_eq!(r.language.as_deref(), Some("fr"));
    assert_eq!(r.segments.len(), 2);
    assert_eq!(r.segments[0].speaker.as_deref(), Some("1"));
    assert_eq!(r.segments[0].text, "Bonjour Alice");
    assert_eq!(r.segments[0].start_ms, Some(100));
    assert_eq!(r.segments[0].end_ms, Some(1200));
    assert_eq!(r.segments[1].speaker.as_deref(), Some("Alice"));
    task.abort();
}

#[test]
fn late_flush_does_not_close_the_next_turn() {
    let mut cfg = VoxtralSTTConfig::new("fixture");
    cfg.realtime_model = "voxtral-mini-transcribe-realtime-3-1".into();
    let mut turns = turns::Turns::default();
    for word in ["first", "second"] {
        for event in [
            json!({"type":"turn.start"}),
            json!({"type":"transcription.text.delta","text":word}),
            json!({"type":"turn.eager_end"}),
            json!({"type":"turn.resume"}),
        ] {
            assert!(!turns.feed(&cfg, &event, true).unwrap());
        }
        assert!(turns.feed(&cfg, &json!({"type":"turn.end"}), true).unwrap());
        if word == "first" {
            turns.close(&cfg);
        }
    }
    let ack = json!({"type":"transcription.flush_done"});
    turns.feed(&cfg, &ack, true).unwrap();
    assert!(turns.deadline.is_some());
    turns
        .feed(
            &cfg,
            &json!({"type":"transcription.text.delta","text":" word"}),
            true,
        )
        .unwrap();
    turns.feed(&cfg, &ack, true).unwrap();
    assert!(turns.deadline.is_none());
    let finals: Vec<_> = turns
        .ready
        .into_iter()
        .filter(|r| r.is_final)
        .map(|r| r.text)
        .collect();
    assert_eq!(finals, ["first", "second word"]);
}

#[test]
fn switch_and_pause_split_speakers_without_repeating_the_summary() {
    let mut cfg = VoxtralSTTConfig::new("fixture");
    cfg.diarize = true;
    cfg.turn_detection = None;
    let mut turns = turns::Turns::default();
    for (id, word) in [("speaker_1", "Hi"), ("speaker_1", "!"), ("UU", " Hey")] {
        turns
            .feed(
                &cfg,
                &json!({"type":"transcription.segment","speaker_id":id,"text":word}),
                true,
            )
            .unwrap();
    }
    let deadline = turns.deadline.unwrap();
    turns
        .feed(
            &cfg,
            &json!({"type":"transcription.segment","text":" "}),
            true,
        )
        .unwrap();
    assert_eq!(turns.deadline, Some(deadline));
    turns.close(&cfg);
    turns
        .feed(
            &cfg,
            &json!({"type":"transcription.done","text":"Hi! Hey"}),
            false,
        )
        .unwrap();
    assert_eq!(turns.ready.iter().filter(|r| r.is_speech_start).count(), 2);
    let finals: Vec<_> = turns
        .ready
        .into_iter()
        .filter(|r| r.is_final)
        .map(|r| (r.segments[0].speaker.clone(), r.text))
        .collect();
    assert_eq!(
        finals,
        [(Some("1".into()), "Hi!".into()), (None, "Hey".into())]
    );
}

#[test]
fn legacy_model_waits_for_late_words_without_flushing() {
    let mut cfg = VoxtralSTTConfig::new("fixture");
    cfg.realtime_model = "voxtral-mini-transcribe-realtime-3-0".into();
    let mut turns = turns::Turns::default();
    for event in [
        json!({"type":"turn.start"}),
        json!({"type":"transcription.text.delta","text":"I"}),
        json!({"type":"turn.end"}),
        json!({"type":"turn.start"}),
        json!({"type":"transcription.text.delta","text":" agree"}),
    ] {
        assert!(!turns.feed(&cfg, &event, true).unwrap());
    }
    turns.close(&cfg);
    turns
        .feed(
            &cfg,
            &json!({"type":"transcription.text.delta","text":"Yes"}),
            true,
        )
        .unwrap();
    turns
        .feed(
            &cfg,
            &json!({"type":"transcription.done","text":"I agree Yes"}),
            false,
        )
        .unwrap();
    let finals: Vec<_> = turns
        .ready
        .into_iter()
        .filter(|r| r.is_final)
        .map(|r| r.text)
        .collect();
    assert_eq!(finals, ["I agree", "Yes"]);
}

#[test]
fn diagnostics_hide_credentials_and_custom_endpoints() {
    let mut cfg = VoxtralSTTConfig::new("private-key");
    cfg.base_url = "https://example.org/private-path".into();
    cfg.realtime_url = Some("wss://example.org/live?token=private-token".into());
    let provider = VoxtralSTTProvider::new(cfg).unwrap();
    let debug = format!("{provider:?}");
    assert!(debug.contains("voxtral-mini-transcribe-3-1"));
    assert!(!debug.contains("private-"));
}

//! Dialogue synthesis (RFC §12.2) against a scripted local WebSocket.
use super::*;
use crate::{GradiumTtsConfig, GradiumTtsProvider};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{TryStreamExt, stream};
use roomkit::voice::{DialogueTurn, TtsProvider};
use serde_json::json;
use std::collections::BTreeMap;
use tokio::sync::oneshot;

fn cast() -> BTreeMap<String, String> {
    [("Zoe".into(), "z".into()), ("Ada".into(), "a".into())].into()
}

fn script() -> Vec<DialogueTurn> {
    let mut first = DialogueTurn::new("Zoe", "Listen.");
    first.style = Some("whispering".into());
    vec![
        first,
        DialogueTurn::new("Zoe", "Again."),
        DialogueTurn::new("Ada", "Okay."),
    ]
}

fn provider(addr: std::net::SocketAddr) -> GradiumTtsProvider {
    let mut tts = GradiumTtsProvider::new(GradiumTtsConfig::new("fixture"))
        .unwrap()
        .with_turn_gap(4)
        .unwrap()
        .with_padding_bonus(-0.75)
        .unwrap();
    tts.point_at(addr).unwrap();
    tts
}

#[test]
fn invalid_timing_is_refused_before_connecting() {
    let tts = || GradiumTtsProvider::new(GradiumTtsConfig::new("fixture")).unwrap();
    assert!(tts().with_turn_gap(251).is_err());
    assert!(tts().with_padding_bonus(f64::NAN).is_err());
    assert!(tts().with_padding_bonus(-2.1).is_err());
    assert!(tts().with_padding_bonus(5.1).is_err());
}

#[tokio::test]
async fn missing_voice_reports_the_cause_without_echoing_the_payload() {
    let (listener, addr) = listen().await;
    let fake = tokio::spawn(async move {
        let mut ws = accept(&listener, "tts").await;
        read(&mut ws).await;
        send(
            &mut ws,
            json!({"type":"error","code":1011,
            "message":"Embeddings not found for private payload"}),
        )
        .await;
    });
    let err = provider(addr)
        .synthesize_dialogue(&script(), &cast())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("voice is unavailable"));
    assert!(!err.to_string().contains("private payload"));
    fake.await.unwrap();
}

#[tokio::test]
async fn a_script_uses_one_mix_in_first_appearance_order_and_keeps_the_transcript() {
    let (listener, addr) = listen().await;
    let fake = tokio::spawn(async move {
        let mut ws = accept(&listener, "tts").await;
        assert_eq!(
            read(&mut ws).await,
            json!({"type":"setup","model_name":"full-duplex-tts",
            "voice_id":"z","additional_voice_ids":["a"],"output_format":"pcm_16000",
            "json_config":{"turn_gap":4,"padding_bonus":-0.75,"separate_output_streams":false}})
        );
        send(&mut ws, json!({"type":"ready","sample_rate":16000})).await;
        for (id, text) in [
            (0, "[whispering] Listen."),
            (0, "[none] Again."),
            (1, "Okay."),
        ] {
            assert_eq!(
                read(&mut ws).await,
                json!({"type":"text","speaker_id":id,"text":text})
            );
        }
        assert_eq!(read(&mut ws).await, json!({"type":"end_of_stream"}));
        send(&mut ws, json!({"type":"audio","audio":"AQIDBA=="})).await;
        send(&mut ws, json!({"type":"end_of_stream"})).await;
    });
    let tts = provider(addr);
    assert!(tts.supports_dialogue_streaming());
    assert_eq!(tts.max_dialogue_speakers(), 3);
    let mut voices = cast();
    voices.insert("Unused".into(), "unused".into());
    let clip = tts.synthesize_dialogue(&script(), &voices).await.unwrap();
    assert_eq!(
        clip.transcript.as_deref(),
        Some("Zoe: Listen.\nZoe: Again.\nAda: Okay.")
    );
    assert_eq!(clip.duration_seconds, Some(2.0 / 16000.0));
    let wav = STANDARD
        .decode(clip.url.strip_prefix("data:audio/wav;base64,").unwrap())
        .unwrap();
    assert_eq!(&wav[24..28], &16000_u32.to_le_bytes());
    assert_eq!(&wav[44..], &[1, 2, 3, 4]);
    fake.await.unwrap();
}

#[tokio::test]
async fn plays_before_the_next_line_and_drains_after_the_last_line() {
    let (listener, addr) = listen().await;
    let fake = tokio::spawn(async move {
        let mut ws = accept(&listener, "tts").await;
        assert_eq!(read(&mut ws).await["voice_id"], "a");
        send(&mut ws, json!({"type":"ready"})).await;
        assert_eq!(read(&mut ws).await["speaker_id"], 1);
        send(
            &mut ws,
            json!({"type":"audio","audio":"AQI=","start_s":0.08}),
        )
        .await;
        assert_eq!(read(&mut ws).await["speaker_id"], 0);
        assert_eq!(read(&mut ws).await["type"], "end_of_stream");
        send(&mut ws, json!({"type":"audio","audio":"AwQ="})).await;
        send(&mut ws, json!({"type":"end_of_stream"})).await;
    });
    let tts = provider(addr);
    let voices = cast();
    let (go, wait) = oneshot::channel::<()>();
    let turns = stream::iter([Ok(DialogueTurn::new("Zoe", "Hello."))]).chain(stream::once(async {
        wait.await.unwrap();
        Ok(DialogueTurn::new("Ada", "Hi."))
    }));
    let mut mix = tts.synthesize_dialogue_stream_input(turns.boxed(), &voices);
    let first = mix.try_next().await.unwrap().unwrap();
    assert_eq!(first.timestamp_ms, Some(80));
    assert_eq!(&first.data[..], &[1, 2]);
    go.send(()).unwrap();
    assert_eq!(&mix.try_next().await.unwrap().unwrap().data[..], &[3, 4]);
    assert!(mix.try_next().await.unwrap().unwrap().is_final);
    assert!(mix.try_next().await.unwrap().is_none());
    fake.await.unwrap();
}

#[tokio::test]
async fn words_and_separate_tracks_are_attributed_by_stream_id() {
    let (listener, addr) = listen().await;
    let fake = tokio::spawn(async move {
        let mut ws = accept(&listener, "tts").await;
        let setup = read(&mut ws).await;
        assert_eq!(setup["additional_voice_ids"], json!(["m", "z"]));
        assert_eq!(setup["json_config"]["separate_output_streams"], true);
        send(&mut ws, json!({"type":"ready"})).await;
        assert_eq!(read(&mut ws).await["speaker_id"], 2);
        while read(&mut ws).await["type"] != "end_of_stream" {}
        send(
            &mut ws,
            json!({"type":"text","stream_id":1,"text":"Wow","start_s":0.2,"stop_s":0.6}),
        )
        .await;
        for id in [2, 0, 1] {
            send(
                &mut ws,
                json!({"type":"audio","stream_id":id,"audio":"AQI="}),
            )
            .await;
        }
        send(&mut ws, json!({"type":"end_of_stream"})).await;
    });
    let mut voices = cast();
    voices.insert("Max".into(), "m".into());
    let tts = provider(addr);
    let turns = stream::iter(script().into_iter().map(Ok)).boxed();
    let events: Vec<_> = tts
        .dialogue_events(turns, &voices, true)
        .try_collect()
        .await
        .unwrap();
    assert_eq!(
        events
            .iter()
            .map(|e| e.speaker.as_deref().unwrap())
            .collect::<Vec<_>>(),
        ["Max", "Zoe", "Ada", "Max"]
    );
    assert_eq!(events[0].text.as_deref(), Some("Wow"));
    assert_eq!(
        (events[0].start_s, events[0].stop_s),
        (Some(0.2), Some(0.6))
    );
    fake.await.unwrap();
}

#[tokio::test]
async fn a_bad_server_message_never_yields_a_successful_final_marker() {
    for (msg, reason) in [
        (json!({"type":"end_of_stream"}), "prematurely"),
        (json!({"type":"audio","audio":"AQ=="}), "incomplete PCM"),
        (
            json!({"type":"text","stream_id":7,"text":"Hi","start_s":0,"stop_s":1}),
            "speaker index",
        ),
        (
            json!({"type":"text","stream_id":0,"text":"Hi","start_s":1,"stop_s":0}),
            "Reversed",
        ),
    ] {
        let (listener, addr) = listen().await;
        let fake = tokio::spawn(async move {
            let mut ws = accept(&listener, "tts").await;
            read(&mut ws).await;
            send(&mut ws, json!({"type":"ready"})).await;
            while read(&mut ws).await["type"] != "end_of_stream" {}
            send(&mut ws, msg).await;
        });
        let tts = provider(addr);
        let voices = cast();
        let lines = script();
        let mut output = tts.synthesize_dialogue_stream(&lines, &voices);
        let err = output.try_next().await.unwrap_err();
        assert!(err.to_string().contains(reason), "{err}");
        assert!(output.try_next().await.unwrap().is_none());
        fake.await.unwrap();
    }
}

#[tokio::test]
async fn invalid_scripts_never_open_a_socket() {
    let (listener, addr) = listen().await;
    let tts = provider(addr);
    let voices = cast();
    let mut lines = script();
    lines.last_mut().unwrap().style = Some("unknown".into());
    for bad in [
        lines,
        vec![],
        vec![DialogueTurn::new("Ada", "hey")],
        vec![DialogueTurn::new("Unknown", "hi")],
    ] {
        tokio::time::timeout(
            std::time::Duration::from_secs(1),
            tts.synthesize_dialogue(&bad, &voices),
        )
        .await
        .unwrap()
        .unwrap_err();
    }
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(25), listener.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn dropping_the_mix_closes_the_request_and_drops_pending_input() {
    let (listener, addr) = listen().await;
    let fake = tokio::spawn(async move {
        let mut ws = accept(&listener, "tts").await;
        let _setup = read(&mut ws).await;
        send(&mut ws, json!({"type":"ready"})).await;
        let _first = read(&mut ws).await;
        send(&mut ws, json!({"type":"audio","audio":"AQI="})).await;
        assert!(!matches!(ws.next().await, Some(Ok(Message::Text(_)))));
    });
    let tts = provider(addr);
    let voices = cast();
    let (go, wait) = oneshot::channel::<DialogueTurn>();
    let lines = stream::iter([Ok(DialogueTurn::new("Ada", "Hi."))])
        .chain(stream::once(async { Ok(wait.await.unwrap()) }));
    let mut output = tts.synthesize_dialogue_stream_input(lines.boxed(), &voices);
    assert!(output.try_next().await.unwrap().is_some());
    drop(output);
    assert!(go.is_closed());
    fake.await.unwrap();
}

#[tokio::test]
async fn an_unknown_speaker_aborts_the_open_stream_before_the_bad_line() {
    let (listener, addr) = listen().await;
    let fake = tokio::spawn(async move {
        let mut ws = accept(&listener, "tts").await;
        let _setup = read(&mut ws).await;
        send(&mut ws, json!({"type":"ready"})).await;
        assert_eq!(read(&mut ws).await["speaker_id"], 0);
        assert!(!matches!(ws.next().await, Some(Ok(Message::Text(_)))));
    });
    let tts = provider(addr);
    let voices = cast();
    let lines = stream::iter([
        Ok(DialogueTurn::new("Ada", "Hi.")),
        Ok(DialogueTurn::new("Unknown", "No.")),
    ]);
    let mut output = tts.synthesize_dialogue_stream_input(lines.boxed(), &voices);
    let err = output.try_next().await.unwrap_err();
    assert!(err.to_string().contains("Unmapped"));
    assert!(output.try_next().await.unwrap().is_none());
    fake.await.unwrap();
}

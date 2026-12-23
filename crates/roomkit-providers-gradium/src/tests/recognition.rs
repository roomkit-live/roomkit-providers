use super::*;
use crate::{GradiumSttConfig, GradiumSttProvider};
use bytes::Bytes;
use futures_util::{TryStreamExt, stream};
use roomkit::voice::{AudioChunk, SttProvider, pipeline::DuplexTurns};
use serde_json::json;
use tokio::sync::oneshot;

fn prediction(probability: f64) -> Value {
    json!({"type":"step","vad":[{"horizon_s":0.5,"inactivity_prob":1.0},{"horizon_s":2.0,"inactivity_prob":probability}]})
}

async fn one_turn(ws: &mut Peer, n: u32, first: &str, last: &str) {
    send(ws, json!({"type":"text","text":first,"start_s":0.4})).await;
    send(ws, prediction(0.95)).await;
    send(ws, prediction(0.2)).await;
    send(ws, json!({"type":"end_text","stop_s":1.2})).await;
    send(ws, prediction(0.95)).await;
    send(ws, prediction(0.95)).await;
    assert_eq!(read(ws).await, json!({"type":"flush","flush_id":n}));
    // The acknowledgement belongs to this turn. Final words can precede it.
    send(ws, json!({"type":"flushed","flush_id":n+3})).await;
    send(ws, json!({"type":"text","text":last,"start_s":1.4})).await;
    send(ws, json!({"type":"flushed","flush_id":n})).await;
}

#[tokio::test]
async fn two_turns_on_one_connection_interrupt_playback_and_commit_the_last_words_once() {
    let (listener, addr) = listen().await;
    let fake = tokio::spawn(async move {
        let mut ws = accept(&listener, "asr").await;
        let setup = read(&mut ws).await;
        assert_eq!(setup["input_format"], "pcm_16000");
        assert_eq!(setup["json_config"]["language"], "en");
        send(&mut ws, json!({"type":"ready"})).await;
        assert_eq!(read(&mut ws).await["type"], "audio");
        one_turn(&mut ws, 1, "first", "question").await;
        one_turn(&mut ws, 2, "another", "question").await;
        assert_eq!(read(&mut ws).await["type"], "end_of_stream");
        send(&mut ws, json!({"type":"end_of_stream"})).await;
    });
    let mut config = GradiumSttConfig::new("fixture");
    config.vad_steps = 2;
    let mut stt = GradiumSttProvider::new(config).unwrap();
    stt.point_at(addr).unwrap();
    let (stop, stopped) = oneshot::channel::<()>();
    let chunk = AudioChunk::new(Bytes::from(vec![0; 2560]));
    let audio = stream::iter([Ok(chunk)]).chain(stream::once(async move {
        stopped.await.unwrap();
        let mut end = AudioChunk::new(Bytes::new());
        end.is_final = true;
        Ok(end)
    }));
    let mut turns = DuplexTurns::new(stt.transcribe_stream(audio.boxed(), Some("en")));
    assert!(
        turns
            .during_playback("welcome", || false, std::future::pending())
            .await
            .unwrap()
    );
    assert_eq!(
        turns.next_turn().await.unwrap().as_deref(),
        Some("first question")
    );
    assert_eq!(
        turns.next_turn().await.unwrap().as_deref(),
        Some("another question")
    );
    stop.send(()).unwrap();
    assert_eq!(turns.next_turn().await.unwrap(), None);
    fake.await.unwrap();
}

#[tokio::test]
async fn finite_audio_drains_the_last_partial_pcm_block_and_pending_text() {
    let (listener, addr) = listen().await;
    let fake = tokio::spawn(async move {
        let mut ws = accept(&listener, "asr").await;
        let _setup = read(&mut ws).await;
        send(&mut ws, json!({"type":"ready"})).await;
        let msg = read(&mut ws).await;
        assert_eq!(msg, json!({"type":"audio","audio":"AQIDBA=="}));
        assert_eq!(read(&mut ws).await["type"], "end_of_stream");
        send(&mut ws, json!({"type":"text","text":"new","start_s":0.16})).await;
        send(&mut ws, json!({"type":"text","text":"news","start_s":0.16})).await;
        send(&mut ws, json!({"type":"end_of_stream"})).await;
    });
    let mut stt = GradiumSttProvider::new(GradiumSttConfig::new("fixture")).unwrap();
    stt.point_at(addr).unwrap();
    let inputs = stream::iter([
        Ok(AudioChunk::new(Bytes::from_static(&[1, 2]))),
        Ok(AudioChunk::new(Bytes::from_static(&[3, 4]))),
    ]);
    let words: Vec<_> = stt
        .transcribe_stream(inputs.boxed(), None)
        .try_collect()
        .await
        .unwrap();
    assert_eq!(words.iter().filter(|r| r.is_final).count(), 1);
    assert_eq!(words.last().unwrap().text, "news");
    fake.await.unwrap();
}

#[test]
fn resumed_speech_resets_the_consecutive_inactivity_count() {
    use crate::turn::{Action, Turn};
    let mut c = GradiumSttConfig::new("fixture");
    c.vad_steps = 2;
    let mut turn = Turn::default();
    assert!(matches!(
        turn.event(&prediction(0.99), &c, false),
        Action::None
    ));
    turn.event(&json!({"type":"text","text":"let me"}), &c, false);
    for p in [0.99, 0.2, 0.99] {
        assert!(matches!(
            turn.event(&prediction(p), &c, false),
            Action::None
        ));
    }
    assert!(matches!(
        turn.event(&prediction(0.99), &c, false),
        Action::Flush(1)
    ));
}

#[tokio::test]
async fn microphone_audio_keeps_flowing_during_flush_and_eos_waits_for_the_ack() {
    let (listener, addr) = listen().await;
    let (record, ready) = oneshot::channel();
    let fake = tokio::spawn(async move {
        let mut ws = accept(&listener, "asr").await;
        let _setup = read(&mut ws).await;
        send(&mut ws, json!({"type":"ready"})).await;
        assert_eq!(read(&mut ws).await["type"], "audio");
        send(&mut ws, json!({"type":"text","text":"hello"})).await;
        send(&mut ws, prediction(1.0)).await;
        assert_eq!(read(&mut ws).await, json!({"type":"flush","flush_id":1}));
        record.send(()).unwrap();
        assert_eq!(read(&mut ws).await["type"], "audio");
        send(&mut ws, json!({"type":"flushed","flush_id":1})).await;
        assert_eq!(read(&mut ws).await["type"], "end_of_stream");
        send(&mut ws, json!({"type":"text","text":"again"})).await;
        send(&mut ws, json!({"type":"end_of_stream"})).await;
    });
    let mut cfg = GradiumSttConfig::new("fixture");
    cfg.vad_steps = 1;
    let mut stt = GradiumSttProvider::new(cfg).unwrap();
    stt.point_at(addr).unwrap();
    let frame = AudioChunk::new(Bytes::from(vec![0; 2560]));
    let tail = frame.clone();
    let audio = stream::iter([Ok(frame)]).chain(stream::once(async move {
        ready.await.unwrap();
        Ok(tail)
    }));
    let words = stt
        .transcribe_stream(audio.boxed(), None)
        .try_collect::<Vec<_>>()
        .await
        .unwrap();
    assert_eq!(
        words
            .into_iter()
            .filter(|w| w.is_speech_end)
            .map(|w| w.text)
            .collect::<Vec<_>>(),
        ["hello", "again"]
    );
    fake.await.unwrap();
}

#[test]
fn conversational_defaults_finish_moderate_predictions_after_speech_resumes() {
    use crate::turn::{Action, Turn};

    let config = GradiumSttConfig::new("fixture");
    let mut turn = Turn::default();
    let text = |value| json!({"type": "text", "text": value});
    turn.event(&text("could you"), &config, false);
    for prob in [0.68, 0.63, 0.25, 0.61, 0.59] {
        assert!(matches!(
            turn.event(&prediction(prob), &config, false),
            Action::None
        ));
    }
    turn.event(&text("repeat that"), &config, false);
    for prob in [0.56, 0.60] {
        assert!(matches!(
            turn.event(&prediction(prob), &config, false),
            Action::None
        ));
    }
    assert!(matches!(
        turn.event(&prediction(0.67), &config, false),
        Action::Flush(1)
    ));
    let Action::Words(result) = turn.event(&json!({"type":"flushed","flush_id":1}), &config, false)
    else {
        panic!("missing confirmed turn")
    };
    assert!(result.is_final);
    assert_eq!(result.text, "could you repeat that");
}

#[tokio::test]
async fn short_buffered_stream_keeps_every_sample_and_respects_the_final_marker() {
    let (listener, addr) = listen().await;
    let fake = tokio::spawn(async move {
        let mut ws = accept(&listener, "asr").await;
        let setup = read(&mut ws).await;
        assert_eq!(setup["json_config"]["language"], "es");
        assert_eq!(setup["json_config"]["custom"], true);
        send(&mut ws, json!({"type":"ready"})).await;
        assert_eq!(read(&mut ws).await["audio"], "AQIDBA==");
        assert_eq!(read(&mut ws).await["type"], "end_of_stream");
        send(&mut ws, json!({"type":"end_of_stream"})).await;
    });
    let mut cfg = GradiumSttConfig::new("fixture");
    cfg.connect_buffer_ms = 300;
    cfg.json_config = Some(serde_json::Map::from_iter([
        ("language".into(), "en".into()),
        ("custom".into(), true.into()),
    ]));
    let mut stt = GradiumSttProvider::new(cfg).unwrap();
    stt.point_at(addr).unwrap();
    let mut last = AudioChunk::new(Bytes::from_static(&[3, 4]));
    last.is_final = true;
    let audio = stream::iter([
        Ok(AudioChunk::new(Bytes::from_static(&[1, 2]))),
        Ok(last),
        Err("read past final".into()),
    ]);
    let words = stt
        .transcribe_stream(audio.boxed(), Some("es"))
        .try_collect::<Vec<_>>()
        .await
        .unwrap();
    assert_eq!(words.len(), 0);
    fake.await.unwrap();
}

#[tokio::test]
async fn never_opens_a_socket_if_the_format_changes_during_buffering() {
    let (listener, addr) = listen().await;
    let mut cfg = GradiumSttConfig::new("fixture");
    cfg.connect_buffer_ms = 100;
    let mut stt = GradiumSttProvider::new(cfg).unwrap();
    stt.point_at(addr).unwrap();
    let a = AudioChunk::new(Bytes::from_static(&[1, 2]));
    let mut b = a.clone();
    b.sample_rate = 8_000;
    let audio = stream::iter([Ok(a), Ok(b)]);
    let failure = stt
        .transcribe_stream(audio.boxed(), None)
        .try_next()
        .await
        .unwrap_err();
    assert!(failure.to_string().contains("PCM16"));
    drop(listener);
}

use super::*;
use crate::{GradiumTtsConfig, GradiumTtsProvider};
use futures_util::{TryStreamExt, stream};
use roomkit::voice::TtsProvider;
use serde_json::json;
use tokio::sync::oneshot;

#[tokio::test]
async fn streamed_words_produce_pcm_before_the_rest_of_the_text_and_drain_on_eos() {
    let (listener, addr) = listen().await;
    let fake = tokio::spawn(async move {
        let mut ws = accept(&listener, "tts").await;
        let setup = read(&mut ws).await;
        assert_eq!(setup["voice_id"], "test-voice");
        assert_eq!(setup["output_format"], "pcm_16000");
        send(&mut ws, json!({"type":"ready","sample_rate":16000})).await;
        assert_eq!(read(&mut ws).await, json!({"type":"text","text":"Hello "}));
        send(&mut ws, json!({"type":"audio","audio":"AQI="})).await;
        assert_eq!(read(&mut ws).await, json!({"type":"text","text":"world."}));
        assert_eq!(read(&mut ws).await["type"], "end_of_stream");
        send(&mut ws, json!({"type":"audio","audio":"AwQ="})).await;
        send(&mut ws, json!({"type":"end_of_stream"})).await;
    });
    let mut tts = GradiumTtsProvider::new(GradiumTtsConfig::new("fixture")).unwrap();
    tts.point_at(addr).unwrap();
    let (go, wait) = oneshot::channel::<()>();
    let tokens =
        stream::iter([Ok("Hel".to_owned()), Ok("lo wor".into())]).chain(stream::once(async {
            wait.await.unwrap();
            Ok("ld.".to_owned())
        }));
    let mut audio = tts.synthesize_stream_input(tokens.boxed(), Some("test-voice"), None);
    let first = audio.try_next().await.unwrap().unwrap();
    assert_eq!(&first.data[..], &[1, 2]);
    assert_eq!(first.sample_rate, 16000);
    go.send(()).unwrap();
    assert_eq!(&audio.try_next().await.unwrap().unwrap().data[..], &[3, 4]);
    assert!(audio.try_next().await.unwrap().unwrap().is_final);
    assert!(audio.try_next().await.unwrap().is_none());
    fake.await.unwrap();
}

#[tokio::test]
async fn dropping_a_reply_stops_the_socket_and_the_next_reply_has_its_own_audio() {
    let (listener, addr) = listen().await;
    let fake = tokio::spawn(async move {
        let mut ws = accept(&listener, "tts").await;
        let _setup = read(&mut ws).await;
        send(&mut ws, json!({"type":"ready"})).await;
        let _word = read(&mut ws).await;
        send(&mut ws, json!({"type":"audio","audio":"Bwg="})).await;
        assert!(!matches!(ws.next().await, Some(Ok(Message::Text(_)))));
        let mut fresh = accept(&listener, "tts").await;
        assert_eq!(read(&mut fresh).await["voice"], "default");
        send(&mut fresh, json!({"type":"ready"})).await;
        assert_eq!(read(&mut fresh).await["text"], "again");
        assert_eq!(read(&mut fresh).await["type"], "end_of_stream");
        send(&mut fresh, json!({"type":"audio","audio":"AQI="})).await;
        send(&mut fresh, json!({"type":"end_of_stream"})).await;
    });
    let mut tts = GradiumTtsProvider::new(GradiumTtsConfig::new("fixture")).unwrap();
    tts.point_at(addr).unwrap();
    let tokens = stream::iter([Ok("first ".to_owned())]).chain(stream::pending());
    let mut reply = tts.synthesize_stream_input(tokens.boxed(), None, None);
    assert!(reply.try_next().await.unwrap().is_some());
    drop(reply);
    let audio = tts.synthesize("again", None).await.unwrap();
    assert_eq!(audio.url, "data:audio/pcm;base64,AQI=");
    fake.await.unwrap();
}

#[tokio::test]
async fn upstream_error_is_terminal_and_does_not_echo_its_payload() {
    let (listener, addr) = listen().await;
    let fake = tokio::spawn(async move {
        let mut ws = accept(&listener, "tts").await;
        let _setup = read(&mut ws).await;
        send(
            &mut ws,
            json!({"type":"error","message":"API key expired (private payload)","code":1008}),
        )
        .await;
    });
    let mut tts = GradiumTtsProvider::new(GradiumTtsConfig::new("fixture")).unwrap();
    tts.point_at(addr).unwrap();
    let error = tts.synthesize("test", None).await.unwrap_err();
    assert_eq!(error.to_string(), "Gradium refused the API key");
    fake.await.unwrap();
}

#[tokio::test]
async fn a_long_reply_can_keep_draining_while_audio_is_arriving() {
    let (listener, addr) = listen().await;
    let (request, mut requested) = tokio::sync::mpsc::channel(1);
    let fake = tokio::spawn(async move {
        let mut ws = accept(&listener, "tts").await;
        let _setup = read(&mut ws).await;
        send(&mut ws, json!({"type":"ready"})).await;
        assert_eq!(read(&mut ws).await["type"], "text");
        assert_eq!(read(&mut ws).await["type"], "end_of_stream");
        send(&mut ws, json!({"type":"audio","audio":"AQI="})).await;
        for _ in 0..2 {
            requested.recv().await.unwrap();
            send(&mut ws, json!({"type":"audio","audio":"AQI="})).await;
        }
        send(&mut ws, json!({"type":"end_of_stream"})).await;
    });
    let mut tts = GradiumTtsProvider::new(GradiumTtsConfig::new("fixture")).unwrap();
    tts.point_at(addr).unwrap();
    let mut stream = tts.synthesize_stream("hello", None, None);
    assert!(!stream.try_next().await.unwrap().unwrap().is_final);
    for _ in 0..2 {
        tokio::time::pause();
        tokio::time::advance(std::time::Duration::from_secs(40)).await;
        tokio::time::resume();
        let mut next = std::pin::pin!(stream.try_next());
        assert!(futures_util::FutureExt::now_or_never(next.as_mut()).is_none());
        request.send(()).await.unwrap();
        assert!(!next.await.unwrap().unwrap().is_final);
    }
    assert!(stream.try_next().await.unwrap().unwrap().is_final);
    fake.await.unwrap();
}

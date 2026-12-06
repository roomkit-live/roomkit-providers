use super::*;
use futures_util::SinkExt;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::{WebSocketStream, accept_async, tungstenite::Message};

type Peer = WebSocketStream<TcpStream>;

async fn send(ws: &mut Peer, v: Value) {
    ws.send(Message::Text(v.to_string().into())).await.unwrap();
}
async fn read(ws: &mut Peer) -> Value {
    let msg = ws.next().await.unwrap().unwrap();
    serde_json::from_str(msg.to_text().unwrap()).unwrap()
}
async fn handshake(listener: TcpListener) -> Peer {
    let (tcp, _) = listener.accept().await.unwrap();
    let mut ws = accept_async(tcp).await.unwrap();
    send(&mut ws, json!({"type":"session.created"})).await;
    let update = read(&mut ws).await;
    assert_eq!(update["type"], "session.update");
    assert_eq!(
        update.pointer("/session/audio/input/format/rate"),
        Some(&json!(16000))
    );
    assert_eq!(
        update.pointer("/session/audio/input/transcription/model"),
        Some(&json!("asr"))
    );
    send(
        &mut ws,
        json!({"type":"session.updated","session":update["session"]}),
    )
    .await;
    ws
}

#[tokio::test]
async fn sends_pcm_and_emits_partial_words_before_the_utterance_finishes() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stt = LlamaCppSttProvider::new(
        &format!("http://{}/v1", listener.local_addr().unwrap()),
        "asr",
    )
    .unwrap();
    let peer = tokio::spawn(async move {
        let mut ws = handshake(listener).await;
        assert_eq!(
            read(&mut ws).await,
            json!({"type":"input_audio_buffer.append","audio":"AQI="})
        );
        for delta in ["Good", " day"] {
            send(
                &mut ws,
                json!({"type":"conversation.item.input_audio_transcription.delta","delta":delta}),
            )
            .await;
        }
        assert_eq!(
            read(&mut ws).await,
            json!({"type":"input_audio_buffer.commit","final":true})
        );
        send(&mut ws,json!({"type":"conversation.item.input_audio_transcription.completed","transcript":"Good day!"})).await;
    });
    let (tx, rx) = tokio::sync::mpsc::channel(1);
    let input = stream::unfold(rx, |mut rx| async { rx.recv().await.map(|v| (Ok(v), rx)) }).boxed();
    let mut words = stt.transcribe_stream(input, None);
    tx.send(AudioChunk::new(vec![1, 2].into())).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        for expected in ["Good", "Good day"] {
            let partial = words.try_next().await.unwrap().unwrap();
            assert!(!partial.is_final);
            assert_eq!(partial.text, expected);
        }
        drop(tx);
        let last = words.try_next().await.unwrap().unwrap();
        assert!(last.is_final);
        assert_eq!(last.text, "Good day!");
        assert!(words.try_next().await.unwrap().is_none());
        peer.await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn early_disconnect_does_not_promote_a_partial_to_final() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stt = LlamaCppSttProvider::new(
        &format!("http://{}/v1", listener.local_addr().unwrap()),
        "asr",
    )
    .unwrap();
    let peer = tokio::spawn(async move {
        let mut ws = handshake(listener).await;
        read(&mut ws).await;
        ws.close(None).await.unwrap();
    });
    let chunk = AudioChunk::new(vec![0, 0].into());
    assert!(stt.transcribe(SttAudio::Chunk(chunk), None).await.is_err());
    peer.await.unwrap();
}

#[tokio::test]
async fn rejects_misaligned_pcm_before_connecting() {
    let stt = LlamaCppSttProvider::new("http://127.0.0.1:1/v1", "asr").unwrap();
    let chunk = AudioChunk::new(vec![1].into());
    let err = stt
        .transcribe(SttAudio::Chunk(chunk), None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("PCM16"));
}

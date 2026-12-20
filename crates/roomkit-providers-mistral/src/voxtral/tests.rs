use super::*;
use axum::{Json, Router, body::Bytes, http::HeaderMap, routing::post};
use futures_util::SinkExt;
use std::fmt::Write;
use tokio::net::TcpListener;
use tokio_tungstenite::accept_async;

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

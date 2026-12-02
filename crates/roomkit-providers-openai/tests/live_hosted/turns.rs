use super::{options, server::*, session};
use roomkit_realtime::RealtimeVoiceProvider;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::time::timeout;

#[tokio::test]
async fn overlapping_turns_close_on_their_own_gaps_and_disconnect_flushes() {
    let (listener, provider) = setup(Duration::from_millis(100), Duration::from_secs(1)).await;
    let mut rx = subscribe(&provider);
    let (next, mut after) = tokio::sync::mpsc::unbounded_channel();
    let server = tokio::spawn(async move {
        let (mut socket, _) = accept(&listener).await;
        started(&mut socket, "speech").await;
        for (kind, delta) in [
            ("session.output_audio.delta", "!bad base64!"),
            ("session.output_audio.delta", "AAA="),
            ("session.output_transcript.delta", ""),
            ("session.input_transcript.delta", " hi"),
            ("session.output_audio.delta", "ABAAEA=="),
            ("session.output_transcript.delta", "good "),
            ("session.output_transcript.delta", "day"),
        ] {
            send(&mut socket, json!({"type":kind,"delta":delta})).await;
        }
        after.recv().await.unwrap();
        send(
            &mut socket,
            json!({"type":"session.output_audio.delta","delta":"ABAAEA=="}),
        )
        .await;
        after.recv().await.unwrap();
        send(
            &mut socket,
            json!({"type":"session.input_transcript.delta","delta":" final "}),
        )
        .await;
        close(&mut socket).await;
    });
    let session = session();
    timeout(Duration::from_secs(4), async {
        provider
            .connect(Arc::clone(&session), &options())
            .await
            .unwrap();
        for want in [
            json!(["audio", [0, 0]]),
            json!(["speech_start"]),
            json!(["user", " hi", false]),
            json!(["response_start"]),
            json!(["audio", [0, 16, 0, 16]]),
            json!(["assistant", "good ", false]),
            json!(["assistant", "day", false]),
        ] {
            assert_eq!(rx.recv().await.unwrap(), want);
        }
        assert!(provider.is_responding(&session.id));
        let mut endings = Vec::new();
        for _ in 0..4 {
            endings.push(rx.recv().await.unwrap());
        }
        let ends = |who: &str, kind: &str| -> Vec<&Value> {
            endings
                .iter()
                .filter(|v| v[0] == who || v[0] == kind)
                .collect()
        };
        assert_eq!(
            ends("user", "speech_end"),
            [&json!(["user", "hi", true]), &json!(["speech_end"])]
        );
        assert_eq!(
            ends("assistant", "response_end"),
            [
                &json!(["assistant", "good day", true]),
                &json!(["response_end"])
            ]
        );
        assert!(!provider.is_responding(&session.id));
        next.send(()).unwrap();
        for want in [
            json!(["response_start"]),
            json!(["audio", [0, 16, 0, 16]]),
            json!(["response_end"]),
        ] {
            assert_eq!(rx.recv().await.unwrap(), want);
        }
        next.send(()).unwrap();
        assert_eq!(rx.recv().await.unwrap(), json!(["speech_start"]));
        assert_eq!(rx.recv().await.unwrap(), json!(["user", " final ", false]));
        provider.disconnect(&session).await.unwrap();
        assert_eq!(rx.recv().await.unwrap(), json!(["user", "final", true]));
        assert_eq!(rx.recv().await.unwrap(), json!(["speech_end"]));
    })
    .await
    .unwrap();
    server.await.unwrap();
}

fn subscribe(provider: &super::OpenAiLiveProvider) -> tokio::sync::mpsc::UnboundedReceiver<Value> {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    macro_rules! boundary {
        ($register:ident, $name:literal) => {{
            let tx = tx.clone();
            provider.$register(Arc::new(move |_| {
                tx.send(json!([$name])).unwrap();
                Box::pin(async { Ok(()) })
            }));
        }};
    }
    boundary!(on_speech_start, "speech_start");
    boundary!(on_speech_end, "speech_end");
    boundary!(on_response_start, "response_start");
    boundary!(on_response_end, "response_end");
    let words = tx.clone();
    provider.on_transcription(Arc::new(move |_, text, role, done| {
        words.send(json!([role, text, done])).unwrap();
        Box::pin(async { Ok(()) })
    }));
    provider.on_audio(Arc::new(move |_, pcm| {
        tx.send(json!(["audio", pcm.to_vec()])).unwrap();
        Box::pin(async { Ok(()) })
    }));
    rx
}

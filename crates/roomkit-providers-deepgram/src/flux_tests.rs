use super::*;
use crate::{audio::Pcm, flux};
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt, TryStreamExt, stream};
use roomkit::voice::pipeline::DuplexTurns;
use tokio::net::TcpListener;
use tokio_tungstenite::{accept_async, tungstenite::Message};

fn config(model: &str) -> DeepgramConfig {
    let mut config = DeepgramConfig::new("fixture");
    config.model = model.into();
    config
}

#[test]
fn flux_uses_v2_turn_options_and_only_hints_the_multilingual_model() {
    let mut config = config("flux-general-multi");
    config.language = "de".into();
    config.eot_threshold = Some(0.55);
    config.eot_timeout_ms = Some(1250);
    config.mip_opt_out = true;
    config.utterance_end_ms = Some(1200);
    let pcm = Pcm {
        rate: 16000,
        channels: 1,
    };
    for (model, hint, expected) in [
        ("flux-general-multi", Some("en-GB"), Some("en-GB")),
        ("flux-general-multi", None, Some("de")),
        ("flux-general-en", None, None),
        ("flux-general-en-v1.0", Some("fr"), None),
        ("flux-general-en-v1.5", Some("fr"), None),
        ("flux-general-multi-v1.0", None, Some("de")),
        ("flux-general-multi-v1.5", Some("fr"), Some("fr")),
    ] {
        config.model = model.into();
        let stt = DeepgramSttProvider::new(config.clone()).unwrap();
        assert_eq!(stt.streaming_url.path(), "/v2/listen");
        assert!(stt.keeps_stream_across_turns());
        assert_eq!(stt.supports_language_override(), expected.is_some());
        let url = flux::stream_url(&config, &stt.streaming_url, hint, pcm).unwrap();
        let q: std::collections::HashMap<_, _> = url.query_pairs().collect();
        assert_eq!(q.get("language_hint").map(AsRef::as_ref), expected);
        for (key, value) in [
            ("model", model),
            ("encoding", "linear16"),
            ("sample_rate", "16000"),
            ("eot_threshold", "0.55"),
            ("eot_timeout_ms", "1250"),
            ("mip_opt_out", "true"),
        ] {
            assert_eq!(q[key], value);
        }
        for key in [
            "language",
            "channels",
            "endpointing",
            "utterance_end_ms",
            "vad_events",
            "eager_eot_threshold",
        ] {
            assert!(!q.contains_key(key), "{key}");
        }
    }
}

#[test]
fn invalid_flux_options_fail_at_setup() {
    for model in [
        "nova-3",
        "flux-general-en-v1",
        "flux-general-multi-v1.50",
        "flux-general-en-v1.0-v1.5",
    ] {
        assert!(!config(model).is_flux());
    }
    for threshold in [f64::NAN, 0.49, 1.01] {
        let mut config = config("flux-general-en");
        config.eot_threshold = Some(threshold);
        assert!(
            DeepgramSttProvider::new(config)
                .unwrap_err()
                .to_string()
                .contains("eot_threshold")
        );
    }
    let mut flux = config("flux-general-en");
    flux.eot_timeout_ms = Some(499);
    assert!(
        DeepgramSttProvider::new(flux)
            .unwrap_err()
            .to_string()
            .contains("eot_timeout_ms")
    );
    let mut nova = config("nova-3");
    nova.eot_threshold = Some(0.7);
    assert!(
        DeepgramSttProvider::new(nova)
            .unwrap_err()
            .to_string()
            .contains("require a Deepgram Flux model")
    );
}

#[tokio::test]
async fn flux_rejects_batch_and_unsupported_pcm_before_connecting() {
    let mut stt = DeepgramSttProvider::new(config("flux-general-en")).unwrap();
    stt.batch_url = Url::parse("http://127.0.0.1:0").unwrap();
    stt.streaming_url = Url::parse("ws://127.0.0.1:0").unwrap();
    let chunk = AudioChunk::new(Bytes::from_static(&[0, 0, 0, 0]));
    let err = stt
        .transcribe(SttAudio::Chunk(chunk.clone()), None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("transcribe_stream"));
    for (channels, rate) in [(2, 16000), (1, 22050)] {
        let mut chunk = chunk.clone();
        chunk.channels = channels;
        chunk.sample_rate = rate;
        let err = stt
            .transcribe_stream(stream::iter([Ok(chunk)]).boxed(), None)
            .try_next()
            .await
            .unwrap_err();
        assert!(err.to_string().contains("mono PCM"), "{err}");
    }
}

fn event(kind: &str, transcript: &str) -> Value {
    json!({"type":"TurnInfo", "event":kind, "turn_index":0, "transcript":transcript,
        "words":[{"word":"there", "end":1.25}], "languages":["en","de"], "end_of_turn_confidence":0.95})
}

#[test]
fn flux_preserves_words_and_distinguishes_partial_text_from_the_turn_boundary() {
    for (kind, start, end) in [
        ("StartOfTurn", true, false),
        ("Update", false, false),
        ("EndOfTurn", false, true),
    ] {
        let result = flux::turn(&event(kind, "hello there")).unwrap().unwrap();
        assert_eq!(result.text, "hello there");
        assert_eq!(
            (
                result.is_speech_start,
                result.is_final,
                result.is_speech_end
            ),
            (start, end, end)
        );
        assert_eq!(result.words[0]["end"], 1.25);
        assert_eq!(result.language.as_deref(), Some("en"));
        assert_eq!(result.confidence, None);
    }
    for kind in ["EagerEndOfTurn", "TurnResumed"] {
        assert!(flux::turn(&event(kind, "hello")).unwrap().is_none());
    }
}

#[tokio::test]
async fn flux_drains_a_revised_turn_once_through_roomkit() {
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut stt = DeepgramSttProvider::new(config("flux-general-multi")).unwrap();
    stt.streaming_url.set_scheme("ws").unwrap();
    stt.streaming_url.set_host(Some("127.0.0.1")).unwrap();
    stt.streaming_url
        .set_port(Some(server.local_addr().unwrap().port()))
        .unwrap();
    let fake = tokio::spawn(async move {
        let (tcp, _) = server.accept().await.unwrap();
        let mut socket = accept_async(tcp).await.unwrap();
        assert!(socket.next().await.unwrap().unwrap().is_binary());
        for frame in [
            json!({"type":"Connected"}),
            event("StartOfTurn", "hi"),
            event("Update", "hi they"),
            event("EagerEndOfTurn", "hi they"),
            event("TurnResumed", "hi there"),
        ] {
            socket.send(Message::text(frame.to_string())).await.unwrap();
        }
        assert_eq!(
            socket.next().await.unwrap().unwrap().into_text().unwrap(),
            r#"{"type":"ForceEndTurn"}"#
        );
        socket
            .send(Message::text(event("EndOfTurn", "Hi there.").to_string()))
            .await
            .unwrap();
        assert_eq!(
            socket.next().await.unwrap().unwrap().into_text().unwrap(),
            r#"{"type":"CloseStream"}"#
        );
        socket.close(None).await.unwrap();
    });
    let audio = stream::iter([Ok(AudioChunk::new(Bytes::from_static(&[0, 0])))]);
    let mut turns = DuplexTurns::new(stt.transcribe_stream(audio.boxed(), Some("en")));
    assert_eq!(
        turns.next_turn().await.unwrap().as_deref(),
        Some("Hi there.")
    );
    assert!(turns.next_turn().await.unwrap().is_none());
    fake.await.unwrap();
}

#[tokio::test]
async fn closing_after_a_confirmed_flux_turn_does_not_repeat_it() {
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut stt = DeepgramSttProvider::new(config("flux-general-en")).unwrap();
    stt.streaming_url =
        Url::parse(&format!("ws://{}/v2/listen", server.local_addr().unwrap())).unwrap();
    let fake = tokio::spawn(async move {
        let (tcp, _) = server.accept().await.unwrap();
        let mut socket = accept_async(tcp).await.unwrap();
        assert!(socket.next().await.unwrap().unwrap().is_binary());
        socket
            .send(Message::text(event("EndOfTurn", "Hello.").to_string()))
            .await
            .unwrap();
        assert_eq!(
            socket.next().await.unwrap().unwrap().into_text().unwrap(),
            r#"{"type":"ForceEndTurn"}"#
        );
        socket
            .send(Message::text(
                r#"{"type":"Warning","code":"FORCE_END_TURN_NO_ACTIVE_TURN"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(
            socket.next().await.unwrap().unwrap().into_text().unwrap(),
            r#"{"type":"CloseStream"}"#
        );
        socket.close(None).await.unwrap();
    });
    let mut chunk = AudioChunk::new(Bytes::from_static(&[0, 0]));
    chunk.is_final = true;
    let mut turns =
        DuplexTurns::new(stt.transcribe_stream(stream::iter([Ok(chunk)]).boxed(), None));
    assert_eq!(turns.next_turn().await.unwrap().as_deref(), Some("Hello."));
    assert!(turns.next_turn().await.unwrap().is_none());
    fake.await.unwrap();
}

#[test]
fn nova_keeps_the_connection_when_finals_define_the_turns() {
    let mut config = DeepgramConfig::new("fixture");
    config.endpointing = Endpointing::Enabled(false);
    config.utterance_end_ms = None;
    let stt = DeepgramSttProvider::new(config).unwrap();
    assert!(stt.keeps_stream_across_turns());
    assert!(!stt.supports_speech_end());
}

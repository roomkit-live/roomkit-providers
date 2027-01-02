//! Whole and incremental speech against a local peer.
use crate::support::{Call, KEY, Peer, https};
use futures_util::{StreamExt, TryStreamExt, stream};
use roomkit::voice::{AudioChunk, TtsProvider};
use roomkit_ai::ProviderError;
use roomkit_providers_qwen::{QwenAudioError, QwenAudioTTSConfig, QwenAudioTTSProvider};
use roomkit_providers_speech::duplex::Text;
use serde_json::json;
use std::time::Duration;
use tokio::{net::TcpListener, sync::mpsc, time};

const VOICES: &str = "/api/v1/services/audio/tts/customization";

fn provider(url: &str, set: impl FnOnce(&mut QwenAudioTTSConfig)) -> QwenAudioTTSProvider {
    let mut config = QwenAudioTTSConfig::new(KEY);
    config.base_url = Some(url.to_owned());
    set(&mut config);
    QwenAudioTTSProvider::new(config).unwrap()
}

fn pieces(parts: &[&str]) -> Text<'static> {
    let parts: Vec<_> = parts.iter().map(|part| Ok((*part).to_owned())).collect();
    stream::iter(parts).boxed()
}

fn sound(chunks: &[AudioChunk]) -> Vec<u8> {
    chunks
        .iter()
        .flat_map(|chunk| chunk.data.to_vec())
        .collect()
}

/// The text of the task up to its end.
async fn words(call: &mut Call) -> Vec<String> {
    let mut words = Vec::new();
    loop {
        let command = call.command().await;
        if command["header"]["action"] == "finish-task" {
            assert_eq!(command["payload"], json!({"input": {}}));
            return words;
        }
        assert_eq!(command["header"]["action"], "continue-task");
        let text = &command["payload"]["input"]["text"];
        words.push(text.as_str().unwrap().to_owned());
    }
}

/// Speak one task: its text, then `audio`.
async fn task(call: &mut Call, audio: &'static [u8]) -> Vec<String> {
    let (id, _) = call.start().await;
    let words = words(call).await;
    call.audio(audio).await;
    call.event(&id, "task-finished", json!({"output": {}}))
        .await;
    words
}

#[tokio::test]
async fn a_voice_speaks_before_the_text_ends() {
    let peer = Peer::new().await;
    let tts = provider(&peer.url(), |config| {
        config.language = Some("zh-YUE".into());
        config.instructions = Some("Calm and warm".into());
        config.sample_rate = 16000;
        config.speed = 1.25;
        config.speech_mode = "similarity".into();
        config.smart_normalization = false;
    });
    assert!(tts.supports_streaming_input());
    assert_eq!(tts.default_voice(), Some("longanhuan_v4"));
    let (say, mut said) = mpsc::unbounded_channel::<String>();
    let text = stream::poll_fn(move |cx| said.poll_recv(cx).map(|t| t.map(Ok))).boxed();
    let (speaker, mut listener) = mpsc::unbounded_channel();
    let service = async {
        let mut call = peer.accept().await;
        let (id, job) = call.start().await;
        assert_eq!(job["task"], "tts");
        assert_eq!(job["function"], "SpeechSynthesizer");
        assert_eq!(job["model"], "qwen-audio-4-tts");
        assert_eq!(job["input"], json!({}));
        assert_eq!(
            job["parameters"],
            json!({
                "text_type": "PlainText",
                "voice": "my-voice",
                "format": "pcm",
                "sample_rate": 16000,
                "rate": 1.25,
                "pitch": 1.0,
                "volume": 50,
                "speech_mode": "similarity",
                "enable_llm_tn": false,
                "language_hints": ["zh-yue"],
                "instruction": "Calm and warm",
            })
        );
        say.send(" ".into()).unwrap();
        say.send("Hello".into()).unwrap();
        assert_eq!(call.command().await["payload"]["input"]["text"], " Hello");
        call.event(&id, "result-generated", json!({"output": {}}))
            .await;
        // A sample is cut between two messages.
        call.audio(&[1, 2, 3]).await;
        call.audio(&[4, 5, 6]).await;
        let first: AudioChunk = listener.recv().await.unwrap();
        assert_eq!((&first.data[..], first.sample_rate), (&[1, 2][..], 16000));
        say.send(" there.".into()).unwrap();
        drop(say);
        assert_eq!(words(&mut call).await, [" there."]);
        call.event(&id, "task-finished", json!({"usage": {"characters": 12}}))
            .await;
        call
    };
    let client = async {
        let mut audio = tts.synthesize_stream_input(text, Some("my-voice"), None);
        while let Some(chunk) = audio.next().await {
            speaker.send(chunk.unwrap()).unwrap();
        }
        drop(speaker);
    };
    let (_call, ()) = tokio::join!(service, client);
    let mut rest = Vec::new();
    while let Some(chunk) = listener.recv().await {
        rest.push(chunk);
    }
    assert_eq!(sound(&rest), [3, 4, 5, 6]);
    assert!(rest.last().unwrap().is_final);
}

#[tokio::test]
async fn a_whole_text_becomes_a_wav_on_one_socket() {
    let peer = Peer::new().await;
    let tts = provider(&peer.url(), |_| {});
    let service = async {
        // Both replies use the same socket.
        let mut call = peer.accept().await;
        assert_eq!(task(&mut call, &[1, 0, 2, 0]).await, ["Hello."]);
        assert_eq!(task(&mut call, &[3, 0]).await, ["Again."]);
        call
    };
    let client = async {
        let whole = tts.synthesize("Hello.", None).await.unwrap();
        assert_eq!(whole.mime_type, "audio/wav");
        assert_eq!(whole.transcript.as_deref(), Some("Hello."));
        assert!(whole.url.starts_with("data:audio/wav;base64,UklGR"));
        let again = tts.synthesize_stream("Again.", Some(""), None);
        assert_eq!(sound(&again.try_collect::<Vec<_>>().await.unwrap()), [3, 0]);
        tts.close().await.unwrap();
    };
    let (mut call, ()) = tokio::join!(service, client);
    assert!(call.next().await.is_none());
}

#[tokio::test]
async fn a_dead_kept_socket_is_replaced() {
    let peer = Peer::new().await;
    let tts = provider(&peer.url(), |_| {});
    let service = async {
        let mut call = peer.accept().await;
        task(&mut call, &[1, 0]).await;
        call.close().await;
        let mut call = peer.accept().await;
        assert_eq!(task(&mut call, &[2, 0]).await, ["Two."]);
        call
    };
    let client = async {
        for (text, audio) in [("One.", [1, 0]), ("Two.", [2, 0])] {
            let chunks = tts.synthesize_stream(text, None, None);
            assert_eq!(sound(&chunks.try_collect::<Vec<_>>().await.unwrap()), audio);
        }
    };
    let (_call, ()) = tokio::join!(service, client);
}

#[tokio::test]
async fn blank_text_says_nothing() {
    let peer = Peer::new().await;
    let tts = provider(&peer.url(), |_| {});
    for text in ["", " \n", "…", " \u{1f60a}\n"] {
        let service = async {
            let mut call = peer.accept().await;
            while call.next().await.is_some() {}
        };
        let silent = tts.synthesize_stream(text, None, None);
        tokio::select! {
            chunks = silent.try_collect::<Vec<_>>() => assert!(sound(&chunks.unwrap()).is_empty()),
            () = service => panic!("the client gave up before its answer"),
        }
    }
}

#[tokio::test]
async fn a_silent_end_stays_out_of_the_text() {
    let peer = Peer::new().await;
    let tts = provider(&peer.url(), |_| {});
    let service = async {
        let mut call = peer.accept().await;
        let first = task(&mut call, &[1, 0]).await;
        assert_eq!(first, ["Ready.", " \u{1f60a} Come", " in."]);
        // The end of a reply stays out of the next one.
        assert_eq!(task(&mut call, &[2, 0]).await, ["5 €"]);
        call
    };
    let client = async {
        for reply in [
            &[
                "Ready. ",
                "\u{1f60a} ",
                "Come ",
                "in. ",
                "\u{2764}\u{fe0f}\n",
            ][..],
            &["5 € "],
        ] {
            let chunks = tts.synthesize_stream_input(pieces(reply), None, None);
            chunks.try_collect::<Vec<_>>().await.unwrap();
        }
    };
    let (_call, ()) = tokio::join!(service, client);
}

#[tokio::test]
async fn a_long_pause_splits_the_reply_in_two_tasks() {
    let peer = Peer::new().await;
    let tts = provider(&peer.url(), |_| {});
    let (say, mut said) = mpsc::unbounded_channel::<String>();
    let text = stream::poll_fn(move |cx| said.poll_recv(cx).map(|t| t.map(Ok))).boxed();
    let service = async {
        let mut call = peer.accept().await;
        let (id, _) = call.start().await;
        say.send("Let me check.".into()).unwrap();
        assert_eq!(
            call.command().await["payload"]["input"]["text"],
            "Let me check."
        );
        // A blocking task keeps the paused clock from running ahead of the sockets.
        let (release, clock) = std::sync::mpsc::channel::<()>();
        let hold = tokio::task::spawn_blocking(move || clock.recv().unwrap_err());
        time::pause();
        time::advance(Duration::from_secs(18)).await;
        time::resume();
        drop(release);
        hold.await.unwrap();
        assert_eq!(words(&mut call).await, [""; 0]);
        call.audio(&[1, 0]).await;
        call.event(&id, "task-finished", json!({})).await;
        // The rest of the reply is a new task on the same socket.
        let (id, _) = call.start().await;
        say.send("Found it.".into()).unwrap();
        drop(say);
        assert_eq!(words(&mut call).await, ["Found it."]);
        call.audio(&[2, 0]).await;
        call.event(&id, "task-finished", json!({})).await;
        call
    };
    let client = tts.synthesize_stream_input(text, None, None);
    let (_call, chunks) = tokio::join!(service, client.try_collect::<Vec<_>>());
    assert_eq!(sound(&chunks.unwrap()), [1, 0, 2, 0]);
}

#[tokio::test]
async fn long_text_leaves_in_messages_the_service_accepts() {
    let peer = Peer::new().await;
    let tts = provider(&peer.url(), |_| {});
    let text = "é".repeat(20_001);
    let service = async {
        let mut call = peer.accept().await;
        let words = task(&mut call, &[1, 0]).await;
        (call, words)
    };
    let client = tts.synthesize_stream(&text, None, None);
    let ((_call, words), chunks) = tokio::join!(service, client.try_collect::<Vec<_>>());
    chunks.unwrap();
    let sizes: Vec<_> = words.iter().map(|part| part.chars().count()).collect();
    assert_eq!(sizes, [20_000, 1]);
}

#[tokio::test]
async fn a_failure_ends_the_reply_and_its_socket() {
    let peer = Peer::new().await;
    let tts = provider(&peer.url(), |_| {});
    let service = async {
        let mut call = peer.accept().await;
        let (id, _) = call.start().await;
        words(&mut call).await;
        call.fail(&id, "Throttling.RateQuota", "private words")
            .await;
        assert!(call.next().await.is_none());

        // An end nobody asked for loses the rest of the text.
        let mut call = peer.accept().await;
        let (id, _) = call.start().await;
        call.event(&id, "task-finished", json!({})).await;
        assert!(call.next().await.is_none() || call.next().await.is_none());

        let mut call = peer.accept().await;
        call.start().await;
        words(&mut call).await;
        call.close().await;
    };
    let client = async {
        let error = tts.synthesize("Hello.", None).await.unwrap_err();
        assert!(!error.to_string().contains("private"));
        let code = &QwenAudioError::of(&error).unwrap().code;
        assert_eq!(code, "Throttling.RateQuota");
        assert!(error.downcast::<ProviderError>().unwrap().retryable);
        let endless = pieces(&["Hello "]).chain(stream::pending()).boxed();
        let cut = tts.synthesize_stream_input(endless, None, None);
        assert!(cut.try_collect::<Vec<_>>().await.is_err());
        let lost = tts.synthesize("Hello.", None).await.unwrap_err();
        assert!(lost.downcast::<ProviderError>().unwrap().retryable);
    };
    tokio::join!(service, client);
}

#[tokio::test]
async fn a_silent_service_is_given_up() {
    let peer = Peer::new().await;
    let tts = provider(&peer.url(), |config| config.timeout_s = 0.05);
    let service = async {
        let mut call = peer.accept().await;
        call.start().await;
        words(&mut call).await;
        assert!(call.next().await.is_none());
    };
    let ((), spoken) = tokio::join!(service, tts.synthesize("Hello.", None));
    assert!(spoken.is_err());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let tts = provider(&url, |config| config.connect_timeout_s = 0.05);
    assert!(tts.synthesize("Hello.", None).await.is_err());
}

#[tokio::test]
async fn voices_come_from_the_service_and_the_account() {
    let presets = QwenAudioTTSProvider::available_voices();
    assert_eq!(presets.len(), 33);
    assert!(presets.iter().all(|voice| voice.id.ends_with("_v4")));
    let row = |id: &str, model: &str, status: &str| json!({"voice_id": id, "target_model": model, "status": status});
    let account = json!({"output": {"voice_list": [
        row("qwen-audio-4-tts-anna-0f1e", "qwen-audio-4-tts", "OK"),
        row("qwen-audio-4-tts-paul-0f1e", "qwen-audio-4-tts", "DEPLOYING"),
        row("qwen-audio-4-live-anna-0f1e", "qwen-audio-4-live", "OK"),
    ]}});
    let (url, requests) = https(VOICES, vec![(200, account); 2]).await;
    let tts = provider(&url, |_| {});
    let all = tts.list_voices(None, None, None).await.unwrap();
    assert_eq!(all.len(), 34);
    let own = all.last().unwrap();
    assert_eq!(own.id, "qwen-audio-4-tts-anna-0f1e");
    assert_eq!(own.name.as_deref(), Some("anna"));
    let american = tts.list_voices(Some("en"), Some("female"), Some("american"));
    let american = american.await.unwrap();
    let names: Vec<_> = american.iter().filter_map(|v| v.name.as_deref()).collect();
    assert_eq!(names, ["Beth", "Cally", "Abby"]);
    assert_eq!(
        requests.lock().unwrap()[0],
        json!({"model": "voice-enrollment",
            "input": {"action": "list_voice", "page_index": 0, "page_size": 100}})
    );
}

#[test]
fn settings_are_checked_before_a_connection() {
    let refused: [fn(&mut QwenAudioTTSConfig); 13] = [
        |c| c.api_key.clear(),
        |c| c.region = "x/y".into(),
        |c| c.base_url = Some("http://files.example".into()),
        |c| c.model = " ".into(),
        |c| c.voice.clear(),
        |c| c.language = Some("fr_CA".into()),
        |c| c.instructions = Some("x".repeat(101)),
        |c| c.instructions = Some(" ".into()),
        |c| c.sample_rate = 12000,
        |c| c.speed = 2.1,
        |c| c.pitch = f64::NAN,
        |c| c.volume = 101,
        |c| c.speech_mode = "fast".into(),
    ];
    for (index, set) in refused.iter().enumerate() {
        let mut config = QwenAudioTTSConfig::new(KEY);
        set(&mut config);
        assert!(QwenAudioTTSProvider::new(config).is_err(), "{index}");
    }
    let tts = QwenAudioTTSProvider::new(QwenAudioTTSConfig::new(KEY)).unwrap();
    assert!(!format!("{tts:?}").contains(KEY));
}

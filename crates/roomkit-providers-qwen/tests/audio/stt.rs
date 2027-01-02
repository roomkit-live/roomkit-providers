//! Live and recorded recognition against a local peer.
use crate::support::{Call, KEY, Peer, https};
use futures_util::{StreamExt, TryStreamExt, stream};
use roomkit::{
    model::AudioContent,
    voice::{
        AudioChunk, AudioFrame, AudioFrameOptions, SttAudio, SttProvider, TranscriptionResult,
    },
};
use roomkit_ai::ProviderError;
use roomkit_providers_client::realtime::UpgradeRefusal;
use roomkit_providers_qwen::{
    QwenAudioError, QwenAudioInputError, QwenAudioSTTConfig, QwenAudioSTTProvider,
};
use roomkit_providers_speech::Audio;
use serde_json::{Value, json};
use tokio::{io::AsyncWriteExt, net::TcpListener};

const FILES: &str = "/api/v1/services/aigc/multimodal-generation/generation";

fn provider(url: &str, set: impl FnOnce(&mut QwenAudioSTTConfig)) -> QwenAudioSTTProvider {
    let mut config = QwenAudioSTTConfig::new(KEY);
    config.base_url = Some(url.to_owned());
    set(&mut config);
    QwenAudioSTTProvider::new(config).unwrap()
}

fn pcm(bytes: usize) -> AudioChunk {
    AudioChunk::new(vec![0; bytes].into())
}

fn microphone(chunks: Vec<AudioChunk>) -> Audio<'static> {
    stream::iter(chunks.into_iter().map(Ok)).boxed()
}

/// The size of each audio message, up to the end of the input.
async fn audio(call: &mut Call) -> Vec<usize> {
    let mut sizes = Vec::new();
    loop {
        let message = call.next().await.unwrap();
        if message.is_text() {
            let command: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
            assert_eq!(command["header"]["action"], "finish-task");
            assert_eq!(command["payload"], json!({"input": {}}));
            return sizes;
        }
        sizes.push(message.into_data().len());
    }
}

async fn heard(call: &mut Call, id: &str, sentence: Value) {
    let output =
        json!({"output": {"sentence": sentence, "text": "whole"}, "usage": {"duration": 1}});
    call.event(id, "result-generated", output).await;
}

#[tokio::test]
async fn a_microphone_yields_sentence_after_sentence() {
    let peer = Peer::new().await;
    let stt = provider(&peer.url(), |config| {
        config.language_hints = vec!["en-US".into(), "es-MX".into(), "en-GB".into()];
        config.vocabulary = [("RoomKit".into(), 5)].into();
        config.context = Some("A call about RoomKit.".into());
        config.near_field = true;
        config.max_sentence_silence_ms = 500;
    });
    assert!(stt.supports_streaming() && stt.supports_speech_end());
    assert!(stt.keeps_stream_across_turns() && !stt.supports_diarization());
    let service = async {
        let mut call = peer.accept().await;
        let (id, job) = call.start().await;
        assert_eq!(job["task"], "asr");
        assert_eq!(job["function"], "recognition");
        assert_eq!(job["model"], "qwen-audio-4-asr-streaming");
        assert_eq!(
            job["parameters"],
            json!({
                "format": "pcm",
                "sample_rate": 16000,
                "language_hints": ["en", "es"],
                "vocabulary": {"RoomKit": 5},
                "vad_model": "near_meeting_16k",
                "max_sentence_silence": 500,
                "intermediate_result_enabled": true,
                "heartbeat": true,
            })
        );
        assert_eq!(
            job["input"],
            json!({"context": [{"role": "user", "content": [
                {"type": "input_text", "text": "A call about RoomKit."},
            ]}]})
        );
        assert_eq!(audio(&mut call).await, [3200]);
        heard(
            &mut call,
            &id,
            json!({"sentence_id": 0, "heartbeat": true, "text": ""}),
        )
        .await;
        heard(
            &mut call,
            &id,
            json!({"sentence_id": 1, "sentence_begin": true, "text": ""}),
        )
        .await;
        let word = json!({"text": "Hello", "begin_time": 100, "end_time": 400, "punctuation": "."});
        heard(
            &mut call,
            &id,
            json!({"sentence_id": 1, "text": "Hel", "stash": {"text": "lo there"}}),
        )
        .await;
        heard(
            &mut call,
            &id,
            json!({"sentence_id": 1, "sentence_end": true, "text": "Hello. ",
                "language": "en", "words": [word], "speaker_id": "1"}),
        )
        .await;
        heard(
            &mut call,
            &id,
            json!({"sentence_id": 2, "sentence_end": true, "text": "Bye.", "language": "unknown"}),
        )
        .await;
        call.event(&id, "task-finished", json!({"output": {}}))
            .await;
        assert!(call.next().await.is_none());
    };
    let client = async {
        let results = stt.transcribe_stream(microphone(vec![pcm(3200)]), None);
        results.try_collect::<Vec<_>>().await.unwrap()
    };
    let ((), results) = tokio::join!(service, client);
    let texts: Vec<_> = results.iter().map(|r| (&*r.text, r.is_final)).collect();
    assert_eq!(
        texts,
        [
            ("", false),
            ("Hel", false),
            ("Hello.", true),
            ("Bye.", true)
        ]
    );
    assert!(results[0].is_speech_start && !results[1].is_speech_start);
    assert!(results[2].is_speech_end && results[3].is_speech_end);
    assert_eq!(results[2].language.as_deref(), Some("en"));
    assert_eq!(results[2].words[0]["end_time"], 400);
    assert_eq!(results[3].language, None);
    // Labels nobody asked for stay out.
    assert_eq!(results[2].segments, []);
}

#[tokio::test]
async fn a_stream_keeps_the_labels_it_can_trust() {
    let peer = Peer::new().await;
    let stt = provider(&peer.url(), |config| {
        config.language_hints = vec!["fr".into()];
    });
    let undeclared = provider(&peer.url(), |_| {});
    for (stt, language, expected) in [
        (&stt, None, None),
        (&stt, Some("en-GB"), Some("en")),
        (&undeclared, None, None),
    ] {
        let service = async {
            let mut call = peer.accept().await;
            let (id, _) = call.start().await;
            audio(&mut call).await;
            let sentence = json!({"sentence_id": 1, "sentence_end": true,
                "text": "Bonjour.", "language": "en"});
            heard(&mut call, &id, sentence).await;
            call.event(&id, "task-finished", json!({"output": {}}))
                .await;
        };
        let results = stt.transcribe_stream(microphone(vec![pcm(3200)]), language);
        let ((), results) = tokio::join!(service, results.try_collect::<Vec<_>>());
        let results = results.unwrap();
        assert_eq!(results[0].text, "Bonjour.");
        assert_eq!(results[0].language.as_deref(), expected);
    }
}

#[tokio::test]
async fn audio_leaves_in_mono_messages_of_a_tenth_of_a_second() {
    let stereo = AudioChunk {
        channels: 2,
        sample_rate: 8000,
        ..pcm(8000)
    };
    let last = AudioChunk {
        is_final: true,
        ..pcm(640)
    };
    for (chunks, sizes) in [
        (vec![pcm(640); 3], vec![1280, 640]),
        (vec![pcm(8000)], vec![3200, 3200, 1600]),
        (vec![stereo], vec![1600, 1600, 800]),
        (vec![pcm(0), last, pcm(640)], vec![640]),
    ] {
        let peer = Peer::new().await;
        let stt = provider(&peer.url(), |_| {});
        let service = async {
            let mut call = peer.accept().await;
            let (id, _) = call.start().await;
            let received = audio(&mut call).await;
            call.event(&id, "task-finished", json!({})).await;
            received
        };
        let client = stt.transcribe_stream(microphone(chunks), None);
        let (received, results) = tokio::join!(service, client.try_collect::<Vec<_>>());
        assert_eq!(received, sizes);
        assert_eq!(results.unwrap(), []);
    }
    // Silence from start to end opens nothing.
    let stt = provider("http://127.0.0.1:9", |_| {});
    let silent = stt.transcribe_stream(microphone(vec![pcm(0)]), None);
    assert_eq!(silent.try_collect::<Vec<_>>().await.unwrap(), []);
}

#[tokio::test]
async fn a_stream_names_speakers_on_request() {
    let peer = Peer::new().await;
    let stt = provider(&peer.url(), |config| config.diarize = true);
    assert!(stt.supports_diarization());
    let service = async {
        let mut call = peer.accept().await;
        let (id, job) = call.start().await;
        assert_eq!(job["parameters"]["speaker_diarization_enabled"], true);
        assert_eq!(job["parameters"]["language_hints"], json!(["fr"]));
        audio(&mut call).await;
        let sentence = json!({"sentence_id": 1, "sentence_end": true, "text": "Bonjour.",
            "speaker_id": "2", "begin_time": 10, "end_time": 900});
        heard(&mut call, &id, sentence).await;
        call.event(&id, "task-finished", json!({})).await;
    };
    let client = stt.transcribe_stream(microphone(vec![pcm(3200)]), Some("fr-CA"));
    let ((), results) = tokio::join!(service, client.try_collect::<Vec<_>>());
    let result = &results.unwrap()[0];
    assert_eq!(result.speaker(), Some("2"));
    assert_eq!(result.segments[0].start_ms, Some(10));
    assert_eq!(result.segments[0].end_ms, Some(900));
}

#[tokio::test]
async fn failures_keep_the_code_and_drop_the_text() {
    for (code, retryable) in [
        ("Throttling.RateQuota", true),
        ("InvalidParameter", false),
        ("InternalError.Algo.InvalidParameter", false),
    ] {
        let peer = Peer::new().await;
        let stt = provider(&peer.url(), |_| {});
        let service = async {
            let mut call = peer.accept().await;
            let command = call.command().await;
            let id = command["header"]["task_id"].as_str().unwrap();
            call.fail(id, code, "private words").await;
        };
        let client = stt.transcribe_stream(microphone(vec![pcm(3200)]), None);
        let ((), results) = tokio::join!(service, client.try_collect::<Vec<_>>());
        let error = results.unwrap_err();
        assert_eq!(QwenAudioError::of(&error).unwrap().code, code);
        let error = error.downcast::<ProviderError>().unwrap();
        assert_eq!(
            error.to_string(),
            format!("QwenAudioSTT: the request was refused with {code}")
        );
        assert_eq!(error.retryable, retryable);
    }
}

#[tokio::test]
async fn a_refused_key_and_a_lost_socket_fail() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let stt = provider(&url, |_| {});
    let service = async {
        let (mut socket, _) = listener.accept().await.unwrap();
        let reply = b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
        socket.write_all(reply).await.unwrap();
        socket.shutdown().await.unwrap();
        socket
    };
    let client = stt.transcribe_stream(microphone(vec![pcm(3200)]), None);
    let (_socket, results) = tokio::join!(service, client.try_collect::<Vec<_>>());
    let error = results.unwrap_err();
    assert_eq!(error.downcast_ref::<UpgradeRefusal>().unwrap().status, 401);

    let peer = Peer::new().await;
    let stt = provider(&peer.url(), |_| {});
    let service = async {
        let mut call = peer.accept().await;
        call.start().await;
        audio(&mut call).await;
        call.close().await;
    };
    let client = stt.transcribe_stream(microphone(vec![pcm(3200)]), None);
    let ((), results) = tokio::join!(service, client.try_collect::<Vec<_>>());
    assert!(results.is_err());
}

async fn transcribed(
    stt: &QwenAudioSTTProvider,
    audio: SttAudio,
    language: Option<&str>,
) -> TranscriptionResult {
    stt.transcribe(audio, language).await.unwrap()
}

#[tokio::test]
async fn a_recording_names_its_speakers() {
    let sentence = |id, speaker, text: &str| {
        json!({"sentence_id": id, "speaker_id": speaker, "text": text,
            "begin_time": id * 1000, "end_time": id * 1000 + 900, "sentence_end": true})
    };
    let reply = json!({
        "text": "Hello. Hi there. ",
        "sentence": sentence(2, 1, "Hi there. "),
        "sentences": [sentence(1, 0, "Hello. "), sentence(2, 1, "Hi there. ")],
        "usage": {"duration": 3},
    });
    let (url, requests) = https(FILES, vec![(200, reply)]).await;
    let stt = provider(&url, |config| {
        config.diarize = true;
        config.context = Some("RoomKit".into());
    });
    let result = transcribed(&stt, SttAudio::Chunk(pcm(3200)), Some("en-US")).await;
    assert_eq!(result.text, "Hello. Hi there.");
    let turns: Vec<_> = result
        .segments
        .iter()
        .map(|s| (s.speaker.as_deref(), &*s.text, s.start_ms, s.end_ms))
        .collect();
    assert_eq!(
        turns,
        [
            (Some("0"), "Hello.", Some(1000), Some(1900)),
            (Some("1"), "Hi there.", Some(2000), Some(2900)),
        ]
    );
    let request = &requests.lock().unwrap()[0];
    assert_eq!(request["model"], "qwen-audio-4-asr");
    assert_eq!(
        request["parameters"],
        json!({"format": "wav", "acoustic_scene": "far_field",
            "diarization_enabled": true, "language_hints": ["en"]})
    );
    let messages = request["input"]["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["content"][0]["type"], "input_text");
    let data = messages[1]["content"][0]["input_audio"]["data"].as_str();
    assert!(data.unwrap().starts_with("data:audio/wav;base64,UklGR"));
}

#[tokio::test]
async fn words_cover_the_whole_recording_or_are_left_out() {
    let words = json!([{"text": "Hello", "begin_time": 0}, {"text": " Bye", "begin_time": 900}]);
    let reply = |text: &str| {
        json!({"text": "Hello. Bye. ",
            "sentence": {"sentence_id": 2, "text": text, "words": words}})
    };
    let replies = vec![(200, reply("Hello. Bye. ")), (200, reply("Bye. "))];
    let (url, _) = https(FILES, replies).await;
    let stt = provider(&url, |_| {});
    let whole = transcribed(&stt, SttAudio::Chunk(pcm(3200)), None).await;
    assert_eq!(whole.words.len(), 2);
    assert_eq!(whole.words[1]["begin_time"], 900);
    let part = transcribed(&stt, SttAudio::Chunk(pcm(3200)), None).await;
    assert_eq!((&*part.text, part.words.len()), ("Hello. Bye.", 0));
}

#[tokio::test]
async fn a_recording_can_stay_at_its_address() {
    let words = json!([{"text": "Hi", "begin_time": 0, "end_time": 300}]);
    let reply =
        json!({"text": "Hi", "sentence": {"sentence_id": 1, "text": "Hi ", "words": words}});
    let (url, requests) = https(FILES, vec![(200, reply); 5]).await;
    let stt = provider(&url, |config| config.near_field = true);
    let mut sources = Vec::new();
    for (address, mime, format) in [
        ("https://files.example/call.mp3?signature=1", None, "mp3"),
        ("https://files.example/42", Some("audio/x-m4a"), "m4a"),
        ("data:audio/mpeg;base64,SUQz", None, "mp3"),
        ("data:;base64,T2dnUw==", Some("audio/ogg"), "ogg"),
    ] {
        let mut content = AudioContent::new(address).unwrap();
        if let Some(mime) = mime {
            content.mime_type = mime.into();
        }
        let result = transcribed(&stt, SttAudio::Content(content), None).await;
        assert_eq!(result.words[0]["text"], "Hi");
        sources.push((address, format));
    }
    let requests = requests.lock().unwrap();
    for (request, (address, format)) in requests.iter().zip(sources) {
        let audio = &request["input"]["messages"][0]["content"][0]["input_audio"];
        assert_eq!(audio["data"], address);
        assert_eq!(
            request["parameters"],
            json!({"format": format, "acoustic_scene": "near_field"})
        );
    }
}

#[tokio::test]
async fn unsendable_audio_is_refused_before_a_request() {
    let stt = provider("http://127.0.0.1:9", |_| {});
    let content = |url: &str, mime: &str| {
        let mut content = AudioContent::new(url).unwrap();
        content.mime_type = mime.into();
        SttAudio::Content(content)
    };
    let format = AudioFrameOptions {
        sample_width: 4,
        ..AudioFrameOptions::default()
    };
    let wide = AudioFrame::new(vec![0; 8].into(), format).unwrap();
    for audio in [
        SttAudio::Chunk(pcm(0)),
        SttAudio::Chunk(pcm(3)),
        SttAudio::Chunk(pcm(8_000_000)),
        SttAudio::Frame(wide),
        content("http://files.example/call.wav", "audio/wav"),
        content("https://files.example/call", "text/plain"),
        content(
            &format!("data:audio/wav;base64,{}", "A".repeat(10_000_000)),
            "",
        ),
    ] {
        let error = stt.transcribe(audio, None).await.unwrap_err();
        assert!(error.is::<QwenAudioInputError>(), "{error}");
    }
    let error = stt.transcribe(SttAudio::Chunk(pcm(320)), Some("french"));
    assert!(error.await.unwrap_err().is::<QwenAudioInputError>());
    let slow = AudioChunk {
        sample_rate: 8000,
        ..pcm(3200)
    };
    let peer = Peer::new().await;
    let stt = provider(&peer.url(), |_| {});
    let service = async {
        let mut call = peer.accept().await;
        call.start().await;
        while call.next().await.is_some() {}
    };
    let mixed = stt.transcribe_stream(microphone(vec![pcm(3200), slow]), None);
    let ((), results) = tokio::join!(service, mixed.try_collect::<Vec<_>>());
    assert!(results.unwrap_err().is::<QwenAudioInputError>());
}

#[tokio::test]
async fn a_refused_recording_reports_its_status() {
    let refusals = vec![
        (
            429,
            json!({"code": "Throttling.RateQuota", "message": "private"}),
        ),
        (400, json!({"code": "a b", "message": "private"})),
        (200, json!({"request_id": "1"})),
    ];
    let (url, _) = https(FILES, refusals).await;
    let stt = provider(&url, |_| {});
    let mut errors = Vec::new();
    for _ in 0..3 {
        let error = stt.transcribe(SttAudio::Chunk(pcm(320)), None).await;
        let error = error.unwrap_err();
        assert!(!error.to_string().contains("private"));
        let code = QwenAudioError::of(&error).map(|error| error.code.clone());
        let error = error.downcast::<ProviderError>().unwrap();
        errors.push((code, error.status_code, error.retryable));
    }
    assert_eq!(
        errors,
        [
            (Some("Throttling.RateQuota".to_owned()), Some(429), true),
            (None, Some(400), false),
            (None, None, false),
        ]
    );
}

#[test]
fn settings_are_checked_before_a_connection() {
    let refused: [fn(&mut QwenAudioSTTConfig); 15] = [
        |c| c.api_key.clear(),
        |c| c.region = "x/y".into(),
        |c| c.base_url = Some("http://files.example".into()),
        |c| c.model = " ".into(),
        |c| c.streaming_model.clear(),
        |c| c.vocabulary = [("RoomKit".into(), 6)].into(),
        |c| c.vocabulary = [(" ".into(), 1)].into(),
        |c| c.vocabulary = (0..51).map(|n| (n.to_string(), 50)).collect(),
        |c| c.context = Some("x".repeat(401)),
        |c| c.max_sentence_silence_ms = 199,
        |c| c.speech_noise_threshold = Some(1.1),
        |c| c.language_hints = vec!["english".into()],
        |c| (c.diarize, c.remove_disfluencies) = (true, true),
        |c| c.timeout_s = 0.,
        |c| c.connect_timeout_s = f64::NAN,
    ];
    for (index, set) in refused.iter().enumerate() {
        let mut config = QwenAudioSTTConfig::new(KEY);
        set(&mut config);
        assert!(QwenAudioSTTProvider::new(config).is_err(), "{index}");
    }
    let stt = QwenAudioSTTProvider::new(QwenAudioSTTConfig::new(KEY)).unwrap();
    assert!(!format!("{stt:?}").contains(KEY));
}

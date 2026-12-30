//! The provider over a small library with the C interface of Vosk.
#![cfg(unix)]
#![expect(clippy::unwrap_used, reason = "a test stops at the first surprise")]
use futures_util::{StreamExt, TryStreamExt, stream};
use roomkit::voice::{AudioChunk, SttAudio, SttProvider, TranscriptionResult};
use roomkit_providers_vosk::{VoskSttOptions, VoskSttProvider};
use std::{path::Path, process::Command, sync::LazyLock};
use tempfile::TempDir;

/// The library, `libvosk.so`, beside the folder of a model.
static INSTALLED: LazyLock<TempDir> = LazyLock::new(|| {
    let folder = TempDir::new().unwrap();
    std::fs::create_dir_all(folder.path().join("model/am")).unwrap();
    std::fs::create_dir_all(folder.path().join("large/am")).unwrap();
    std::fs::write(folder.path().join("large/HCLG.fst"), "").unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake_vosk.c");
    let built = Command::new("cc")
        .args(["-shared", "-fPIC", "-o"])
        .args([&folder.path().join("libvosk.so"), &source])
        .status()
        .unwrap();
    assert!(built.success());
    folder
});

fn open(model: &str, phrases: &[&str], min_confidence: f64) -> VoskSttProvider {
    let options = VoskSttOptions {
        phrases: phrases.iter().map(ToString::to_string).collect(),
        min_confidence,
    };
    let folder = INSTALLED.path();
    VoskSttProvider::new(folder.join("libvosk.so"), folder.join(model), &options).unwrap()
}

const LIST: [&str; 2] = ["oui", "Je  confirme"];

/// A tenth of a second for each sound: a word, or 0 for a silence.
fn sound(script: &[u8]) -> AudioChunk {
    let pcm: Vec<_> = script.iter().flat_map(|&said| [said; 3_200]).collect();
    AudioChunk::new(pcm.into())
}

async fn heard(stt: &VoskSttProvider, chunks: Vec<AudioChunk>) -> Vec<(String, bool, bool)> {
    let audio = stream::iter(chunks.into_iter().map(Ok)).boxed();
    let results: Vec<TranscriptionResult> = stt
        .transcribe_stream(audio, None)
        .try_collect()
        .await
        .unwrap();
    let read = |r: TranscriptionResult| (r.text, r.is_final, r.is_speech_end);
    results.into_iter().map(read).collect()
}

fn partial(text: &str) -> (String, bool, bool) {
    (text.into(), false, false)
}

fn end(text: &str) -> (String, bool, bool) {
    (text.into(), true, true)
}

#[tokio::test]
async fn a_stream_gives_previews_then_each_phrase_at_its_silence() {
    let stt = open("model", &LIST, 0.0);
    // One second in one chunk comes in blocks. The last phrase ends with the stream.
    let sounds = vec![sound(&[0, 0, 1, 1, 0, 0, 2, 3]), sound(&[]), sound(&[0, 1])];
    let expected = [
        partial("oui"),
        partial("oui oui"),
        end("oui oui"),
        partial("je"),
        partial("je confirme"),
        end("je confirme"),
        partial("oui"),
        end("oui"),
    ];
    assert_eq!(heard(&stt, sounds).await, expected);
    assert_eq!(heard(&stt, vec![]).await, []);
}

#[tokio::test]
async fn what_is_not_believed_is_heard_as_nothing() {
    // An unknown sound is not even a preview.
    let stt = open("model", &LIST, 0.0);
    assert_eq!(heard(&stt, vec![sound(&[4, 1, 0])]).await, []);
    // An announced phrase is withdrawn: "confirme" has a confidence of 0.6.
    let stt = open("model", &LIST, 0.9);
    let results = heard(&stt, vec![sound(&[2, 3, 0, 1, 0])]).await;
    let announced = [partial("je"), partial("je confirme"), end("")];
    assert_eq!(results[..3], announced);
    assert_eq!(results[3..], [partial("oui"), end("oui")]);
    // Free speech keeps the words around it.
    let stt = open("model", &[], 0.0);
    assert_eq!(
        heard(&stt, vec![sound(&[4, 1, 0])]).await,
        [partial("oui"), end("oui")]
    );
}

#[tokio::test]
async fn a_passage_joins_what_its_silences_separate() {
    let stt = open("model", &LIST, 0.0);
    let audio = SttAudio::Chunk(sound(&[1, 0, 0, 2, 3]));
    let result = stt.transcribe(audio, None).await.unwrap();
    assert_eq!(result.text, "oui je confirme");
    assert_eq!((result.confidence, result.words.len()), (Some(0.6), 3));
    assert!(result.is_final && !result.is_speech_end);
    let silence = stt.transcribe(SttAudio::Chunk(sound(&[0, 0])), None).await;
    assert_eq!(silence.unwrap(), TranscriptionResult::new(""));
}

#[tokio::test]
async fn failures_name_the_cause_and_no_path() {
    let failure = |stt: VoskSttProvider| async move {
        let failure = stt.warmup().await.unwrap_err().to_string();
        assert!(!failure.contains('/'), "{failure}");
        failure
    };
    assert!(
        failure(open("absent", &[], 0.0))
            .await
            .contains("load the Vosk model")
    );
    assert!(
        failure(open("large", &LIST, 0.0))
            .await
            .contains("limited to phrases")
    );
    assert!(
        failure(open("model", &["oui", "peut-être"], 0.0))
            .await
            .contains("\"peut-être\"")
    );

    let stt = open("model", &[], 0.0);
    let stereo = AudioChunk {
        channels: 2,
        ..sound(&[1])
    };
    for (audio, reason) in [
        (stereo, "mono 16 kHz"),
        (
            AudioChunk {
                sample_rate: 8_000,
                ..sound(&[1])
            },
            "mono 16 kHz",
        ),
        (AudioChunk::new(vec![0; 3].into()), "mono 16 kHz"),
        (sound(&[9]), "transcription failed"),
    ] {
        let failure = stt
            .transcribe(SttAudio::Chunk(audio), None)
            .await
            .unwrap_err();
        assert!(failure.to_string().contains(reason), "{failure}");
    }
    stt.close().await.unwrap();
    stt.close().await.unwrap();
    assert!(
        stt.warmup()
            .await
            .unwrap_err()
            .to_string()
            .contains("closed")
    );
}

#[test]
fn settings_are_checked_before_the_model_is_opened() {
    let library = INSTALLED.path().join("libvosk.so");
    let refused = |library: &Path, model: &str, phrases: &[&str], min_confidence| {
        let options = VoskSttOptions {
            phrases: phrases.iter().map(ToString::to_string).collect(),
            min_confidence,
        };
        VoskSttProvider::new(library, model, &options)
            .unwrap_err()
            .to_string()
    };
    assert!(refused(&library, "", &[], 0.0).contains("folder"));
    for phrases in [&[" "], &["[unk]"], &["oui #0"]] {
        assert!(refused(&library, "model", phrases, 0.0).contains("words only"));
    }
    for confidence in [-0.1, 1.1, f64::NAN] {
        assert!(refused(&library, "model", &[], confidence).contains("between 0 and 1"));
    }
    assert!(refused(Path::new("libvosk.so"), "model", &[], 0.0).contains("absolute path"));
    // A file that is not Vosk.
    let other = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    assert!(refused(&other, "model", &[], 0.0).contains("open the Vosk library"));
}

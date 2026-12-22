//! Speech through a C library built from `fake_neutts.c`, which declares the
//! API on its own: a mistake in the crate's declarations fails here.
#![cfg(test)]
#![cfg(unix)]

use futures_util::{StreamExt, TryStreamExt, stream};
use roomkit::voice::{AudioChunk, StreamingTtsAdapter, TtsProvider};
use roomkit_providers_neutts::{NeuTtsConfig, NeuTtsProvider, NeuralEngine};
use std::{
    env::consts::{DLL_PREFIX, DLL_SUFFIX},
    fs,
    num::NonZeroU16,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
};

/// An installed package and a model folder, under the test's own name.
fn install(test: &str, flags: &[&str]) -> PathBuf {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(test);
    fs::create_dir_all(root.join("neutts/voices")).unwrap();
    fs::create_dir_all(root.join("model")).unwrap();
    let library = format!("neutts/{DLL_PREFIX}neutts{DLL_SUFFIX}");
    let built = Command::new("cc")
        .args(["-shared", "-fPIC", "-o"])
        .arg(root.join(library))
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake_neutts.c"))
        .args(flags)
        .status()
        .expect("a C compiler");
    assert!(built.success());
    // Not in alphabetical order: the first voice of a language is its default.
    let voices = r#"{
        "amelia": {"language": "en", "transcript": "Hello"},
        "louis": {"language": "fr", "transcript": "Hello"},
        "camille": {"language": "fr", "transcript": "Hello"}
    }"#;
    fs::write(root.join("neutts/voices/voices.json"), voices).unwrap();
    for file in ["neutts/voices/louis.mtv", "neutts/voices/camille.mtv"] {
        fs::write(root.join(file), "").unwrap();
    }
    for file in ["neutts-backbone-q8_0.gguf", "neutts-decoder-q8_0.gguf"] {
        fs::write(root.join("model").join(file), "").unwrap();
    }
    root
}

fn config(root: &Path) -> NeuTtsConfig {
    NeuTtsConfig {
        model: Some(root.join("model")),
        threads: NonZeroU16::new(3),
        neural_engine: NeuralEngine::Off,
        seed: Some(0xfedc_ba98_7654_3210),
        ..NeuTtsConfig::new(root.join("neutts"), "fr-CA")
    }
}

fn level(chunk: &AudioChunk) -> i16 {
    i16::from_le_bytes([chunk.data[0], chunk.data[1]])
}

#[tokio::test]
async fn speaks_whole_text_with_the_first_voice_of_the_language() {
    let tts = NeuTtsProvider::new(config(&install("whole", &[]))).unwrap();
    tts.warmup().await.unwrap();
    let frames: Vec<_> = tts
        .synthesize_stream("Yes. No.", None, None)
        .try_collect()
        .await
        .unwrap();
    let (end, speech) = frames.split_last().unwrap();
    assert!(end.is_final && end.data.is_empty());
    assert_eq!(speech.len(), "Yes. No.".len());
    for frame in speech {
        assert_eq!((frame.sample_rate, frame.channels), (24_000, 1));
        assert_eq!((frame.data.len(), frame.is_final), (480, false));
        assert_eq!(level(frame), -16383);
    }
    let clip = tts.synthesize("Yes.", Some("camille")).await.unwrap();
    assert_eq!(clip.duration_seconds, Some(0.04));
    // Both voices are open: the fake aborts if the model closes before them.
    tts.close().await.unwrap();
    tts.close().await.unwrap();
    tts.synthesize("Encore.", None).await.unwrap();
}

#[tokio::test]
async fn a_dropped_stream_stops_the_synthesis_and_frees_the_model() {
    let tts = NeuTtsProvider::new(config(&install("dropped", &[]))).unwrap();
    let mut endless = tts.synthesize_stream("An endless text", None, None);
    assert_eq!(endless.next().await.unwrap().unwrap().data.len(), 480);
    drop(endless);
    // Both wait for the model, which only a stopped synthesis gives back.
    let mut next = tts.synthesize_stream("Suite.", None, None);
    assert!(!next.next().await.unwrap().unwrap().is_final);
    drop(next);
    tts.close().await.unwrap();
}

#[tokio::test]
async fn an_approved_sentence_is_spoken_before_the_reply_ends() {
    let tts = NeuTtsProvider::new(config(&install("approved", &[]))).unwrap();
    let adapter = StreamingTtsAdapter::new(Arc::new(tts.clone())).unwrap();
    let reply = stream::iter([Ok("Hello".into())]).chain(stream::pending());
    let mut speech = adapter.synthesize_stream_input(reply.boxed(), None, None);
    assert!(!speech.next().await.unwrap().unwrap().is_final);
    drop(speech);
    let tokens = stream::iter([Ok("Bon".into()), Ok("jour !".into())]).chain(stream::pending());
    let mut speech = tts.synthesize_stream_input(tokens.boxed(), None, None);
    assert!(!speech.next().await.unwrap().unwrap().is_final);
}

#[tokio::test]
async fn failures_carry_the_reason_and_no_final_frame() {
    let root = install("failures", &[]);
    let tts = NeuTtsProvider::new(config(&root)).unwrap();
    for (text, voice, reason, frames) in [
        (
            "refuse the café",
            None,
            "NeuTTS: refused: refuse the café",
            0,
        ),
        ("too long", None, "limit of 30 seconds", 8),
        ("Yes.", Some("absent"), "unknown NeuTTS voice 'absent'", 0),
        ("Yes.", Some("amelia"), "no voice at", 0),
    ] {
        let results: Vec<_> = tts.synthesize_stream(text, voice, None).collect().await;
        let (last, speech) = results.split_last().unwrap();
        let error = last.as_ref().unwrap_err().to_string();
        assert!(error.contains(reason), "{error}");
        assert_eq!(speech.len(), frames);
    }
    // The engine is still usable.
    tts.synthesize("Yes.", None).await.unwrap();

    let mut options = config(&root);
    options.model = Some(root.join("nowhere"));
    let error = NeuTtsProvider::new(options).unwrap().warmup().await;
    assert!(error.unwrap_err().to_string().contains("Accept the terms"));
}

#[tokio::test]
async fn refuses_a_library_of_another_major_version() {
    let root = install("version", &["-DFAKE_VERSION=\"3.0.0\""]);
    let tts = NeuTtsProvider::new(config(&root)).unwrap();
    let error = tts.warmup().await.unwrap_err().to_string();
    assert_eq!(error, "expected NeuTTS 2.x, found 3.0.0");
}

#[tokio::test]
async fn lists_and_selects_the_voices_of_the_package_and_the_host() {
    let root = install("voices", &[]);
    let own = root.join("own");
    fs::create_dir_all(&own).unwrap();
    fs::write(own.join("reception.mtv"), "").unwrap();
    fs::write(own.join("louis.mtv"), "").unwrap();
    let voices = r#"{
        "reception": {"language": "fr", "transcript": "Hello"},
        "louis": {"language": "fr", "transcript": "Good evening"}
    }"#;
    fs::write(own.join("voices.json"), voices).unwrap();
    let mut options = config(&root);
    options.voices = Some(own.clone());
    // The host's louis replaces the package's, whose file is gone. The fake
    // library speaks lower for a file named louis.
    fs::remove_file(root.join("neutts/voices/louis.mtv")).unwrap();
    for (voice, expected) in [
        (None, 16383),
        (Some("reception"), 16383),
        (Some("louis"), -16383),
    ] {
        options.voice = voice.map(str::to_owned);
        let tts = NeuTtsProvider::new(options.clone()).unwrap();
        assert_eq!(tts.default_voice(), voice);
        let speech = tts.synthesize_stream("Yes.", None, None);
        let frames: Vec<_> = speech.try_collect().await.unwrap();
        assert_eq!(level(&frames[0]), expected);
    }
    let tts = NeuTtsProvider::new(options.clone()).unwrap();
    let ids = |voices: Vec<roomkit::voice::VoiceInfo>| -> Vec<_> {
        voices.into_iter().map(|v| v.id).collect()
    };
    // The host's louis has no known gender.
    let all = tts.list_voices(None, None, None).await.unwrap();
    assert_eq!(ids(all), ["amelia", "camille", "reception", "louis"]);
    let men = tts.list_voices(None, Some("male"), None).await.unwrap();
    assert_eq!(ids(men), [""; 0]);
    let women = tts.list_voices(Some("fr"), Some("female"), None).await;
    assert_eq!(ids(women.unwrap()), ["camille"]);

    options.voices = Some(root.join("nowhere"));
    let tts = NeuTtsProvider::new(options).unwrap();
    let error = tts.warmup().await.unwrap_err().to_string();
    assert!(error.contains("voices.json"), "{error}");
}

#[tokio::test]
async fn silence_needs_no_library() {
    let tts = NeuTtsProvider::new(NeuTtsConfig::new("", "fr")).unwrap();
    for text in ["  ", "👍 …"] {
        let frames: Vec<_> = tts
            .synthesize_stream(text, None, None)
            .try_collect()
            .await
            .unwrap();
        assert!(frames.len() == 1 && frames[0].is_final);
        let input = stream::iter([Ok(text.to_owned())]).boxed();
        let input = tts.synthesize_stream_input(input, None, None);
        assert_eq!(input.count().await, 1);
    }
    let error = tts.synthesize("Yes.", None).await.unwrap_err().to_string();
    assert!(error.contains("installed neutts package"), "{error}");
}

#[test]
fn refuses_unsupported_options_before_opening_files() {
    assert!(NeuTtsProvider::new(NeuTtsConfig::new("", "ru")).is_err());
    assert!(NeuTtsProvider::new(NeuTtsConfig::new("", "en_GB")).is_ok());
}

/// Needs `NEUTTS_LIBRARY`, the folder of the installed `neutts` package, and
/// the model in the Hugging Face cache.
#[tokio::test]
#[ignore = "requires the neutts package and the NeuTTS Mini 1 model"]
async fn real_model_speaks_french_and_survives_interruption() {
    let library = std::env::var_os("NEUTTS_LIBRARY").expect("NEUTTS_LIBRARY");
    let config = NeuTtsConfig::new(library, "fr-CA");
    let tts = NeuTtsProvider::new(config).unwrap();
    tts.warmup().await.unwrap();
    let voices = tts.list_voices(Some("fr"), None, None).await.unwrap();
    assert_eq!(voices.len(), 3);
    let long = "Voici une phrase assez longue pour être interrompue. ".repeat(4);
    let mut speech = tts.synthesize_stream(&long, None, None);
    assert!(!speech.next().await.unwrap().unwrap().data.is_empty());
    drop(speech);
    for voice in voices {
        let clip = tts
            .synthesize("Le train part à 14 h 30.", Some(&voice.id))
            .await
            .unwrap();
        assert!(clip.duration_seconds.unwrap() > 1.);
    }
    // Longer than one call may be.
    let clip = tts.synthesize(&long.repeat(3), None).await.unwrap();
    assert!(clip.duration_seconds.unwrap() > 30.);
    tts.close().await.unwrap();
}

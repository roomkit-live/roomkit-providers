//! Real speech, with the library, the model and a recording of this machine.
#![expect(
    clippy::unwrap_used,
    reason = "a test stops at the first thing that is missing"
)]
use futures_util::{StreamExt, TryStreamExt, stream};
use roomkit::voice::{AudioChunk, SttAudio, SttProvider, TranscriptionResult};
use roomkit_providers_vosk::{VoskSttOptions, VoskSttProvider};
use std::{env::var_os, path::PathBuf};

fn open(phrases: &[&str], min_confidence: f64) -> VoskSttProvider {
    let options = VoskSttOptions {
        phrases: phrases.iter().map(ToString::to_string).collect(),
        min_confidence,
    };
    let library: PathBuf = var_os("VOSK_LIBRARY").unwrap().into();
    VoskSttProvider::new(library, var_os("VOSK_MODEL_DIR").unwrap(), &options).unwrap()
}

/// A mono 16 kHz PCM16 recording that says "Je confirme", then a second of silence.
fn recording() -> AudioChunk {
    let mut wav = hound::WavReader::open(var_os("VOSK_WAV").unwrap()).unwrap();
    assert_eq!((wav.spec().channels, wav.spec().sample_rate), (1, 16_000));
    let mut pcm: Vec<_> = wav
        .samples::<i16>()
        .flat_map(|sample| sample.unwrap().to_le_bytes())
        .collect();
    pcm.resize(pcm.len() + 32_000, 0);
    AudioChunk::new(pcm.into())
}

#[tokio::test]
#[ignore = "requires Vosk, a small French model and a recording of \"Je confirme\""]
async fn a_phrase_of_the_list_is_heard_and_no_other() {
    let stt = open(&["oui", "Je confirme", "écran d'accueil"], 0.9);
    let audio = || SttAudio::Chunk(recording());
    let (first, second) =
        tokio::join!(stt.transcribe(audio(), None), stt.transcribe(audio(), None));
    let first = first.unwrap();
    assert_eq!(first.text, "je confirme");
    assert!(first.confidence.unwrap() >= 0.9);
    // Vosk adds a little noise of its own: the times differ by a hair.
    assert_eq!(first.text, second.unwrap().text);

    let audio = stream::iter([Ok(recording())]).boxed();
    let results: Vec<TranscriptionResult> = stt
        .transcribe_stream(audio, None)
        .try_collect()
        .await
        .unwrap();
    let last = results.last().unwrap();
    assert!(
        last.text == "je confirme" && last.is_speech_end,
        "{results:?}"
    );

    let other = open(&["oui", "non", "arrête"], 0.9);
    let heard = other.transcribe(SttAudio::Chunk(recording()), None).await;
    assert_eq!(heard.unwrap().text, "");
}

#[tokio::test]
#[ignore = "requires Vosk, a small French model and a recording of \"Je confirme\""]
async fn free_speech_needs_no_list_and_a_list_needs_known_words() {
    let free = open(&[], 0.0);
    let heard = free.transcribe(SttAudio::Chunk(recording()), None).await;
    assert_eq!(heard.unwrap().text, "je confirme");
    let unknown = open(&["oui", "xyzzyx"], 0.0).warmup().await.unwrap_err();
    assert!(unknown.to_string().contains("xyzzyx"));
}

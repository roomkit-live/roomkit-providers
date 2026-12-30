//! Real speech, with the weights and a recording of this machine.
#![expect(
    clippy::unwrap_used,
    reason = "a test stops at the first thing that is missing"
)]
use roomkit::voice::{
    AudioChunk, AudioFrame, AudioFrameOptions, SttAudio, SttProvider, WakeWordDetector,
};
use roomkit_providers_tinyasr::{
    TinyAsrSttOptions, TinyAsrSttProvider, TinyAsrWakeWordConfig, TinyAsrWakeWordDetector,
};
use std::path::PathBuf;

fn directory() -> PathBuf {
    std::env::var_os("TINYASR_MODEL_DIR").unwrap().into()
}

/// A mono 16 kHz PCM16 recording that begins with "Salut Marcel".
fn recording() -> Vec<u8> {
    let mut wav = hound::WavReader::open(std::env::var_os("TINYASR_WAV").unwrap()).unwrap();
    assert_eq!((wav.spec().channels, wav.spec().sample_rate), (1, 16_000));
    wav.samples::<i16>()
        .flat_map(|sample| sample.unwrap().to_le_bytes())
        .collect()
}

#[tokio::test]
#[ignore = "requires the TinyASR French pack and a recording that begins with \"Salut Marcel\""]
async fn speech_is_transcribed_in_the_language_asked_for() {
    let path = directory().join("fr-de.tzf");
    let stt = TinyAsrSttProvider::new(path, &TinyAsrSttOptions::default()).unwrap();
    stt.warmup().await.unwrap();
    let audio = SttAudio::Chunk(AudioChunk::new(recording().into()));
    let (first, second) = tokio::join!(
        stt.transcribe(audio.clone(), None),
        stt.transcribe(audio.clone(), Some("fr-CA")),
    );
    let text = first.unwrap().text;
    assert!(text.to_lowercase().contains("marcel"), "{text}");
    assert_eq!(text, second.unwrap().text);
    let other = stt.transcribe(audio, Some("ja")).await.unwrap_err();
    assert!(other.to_string().contains("fr, de"), "{other}");
    stt.close().await.unwrap();
}

#[test]
#[ignore = "requires the TinyASR French pack and a recording that begins with \"Salut Marcel\""]
fn a_wake_phrase_is_heard_once_with_the_time_of_its_start() {
    let config = TinyAsrWakeWordConfig::default();
    let detector =
        TinyAsrWakeWordDetector::french(directory(), &["hey alexa", "salut marcel"], &config)
            .unwrap();
    // A second of silence, the recording, then silence.
    let mut audio = vec![0; 32_000];
    audio.extend(recording());
    audio.extend(vec![0; 64_000]);
    let mut heard = Vec::new();
    for (index, data) in audio.as_chunks::<640>().0.iter().enumerate() {
        let frame = AudioFrame::new(data.to_vec().into(), AudioFrameOptions::default()).unwrap();
        if let Some(detection) = detector.process(&frame, "microphone").unwrap() {
            let now = f64::from(u32::try_from(index + 1).unwrap()) * 20.0;
            heard.push((detection.phrase, now - detection.elapsed_ms));
        }
    }
    assert_eq!(heard.len(), 1, "{heard:?}");
    let (phrase, start) = heard.pop().unwrap();
    assert_eq!(phrase, "salut marcel");
    assert!((500.0..2_500.0).contains(&start), "{start}");
    detector.close();
}

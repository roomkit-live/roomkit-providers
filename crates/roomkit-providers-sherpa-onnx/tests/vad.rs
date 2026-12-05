//! Check model identity, turn audio, independent callers and a restart mid-utterance.
use roomkit::{
    ChannelError,
    voice::{
        AudioFrame, AudioFrameOptions,
        pipeline::{VadEventType, VadProvider},
    },
};
use roomkit_providers_sherpa_onnx::{SherpaOnnxVadConfig, SherpaOnnxVadProvider};
use std::{env, fs, path::Path};

#[test]
fn incompatible_files_are_rejected_before_native_loading() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    assert!(
        SherpaOnnxVadProvider::new(path, SherpaOnnxVadConfig::default())
            .unwrap_err()
            .to_string()
            .contains("SHA-256 mismatch")
    );
}

#[test]
#[ignore = "requires TEN_VAD_MODEL and SHERPA_STT_TEST_PCM containing one spoken utterance"]
fn real_turns_preserve_onset_and_other_streams_stay_silent() -> Result<(), ChannelError> {
    let source = tempfile::NamedTempFile::new()?;
    fs::copy(env::var("TEN_VAD_MODEL")?, source.path())?;
    let vad = SherpaOnnxVadProvider::new(source.path(), SherpaOnnxVadConfig::default())?;
    source.close()?; // Each stream still opens the same verified export.
    let mut audio = vec![0; 32_000];
    audio.extend(fs::read(env::var("SHERPA_STT_TEST_PCM")?)?);
    audio.resize(audio.len() + 64_000, 0);
    let mut first = None;
    let mut last = None;
    for (index, block) in audio.chunks(640).enumerate() {
        let frame = |data: Vec<u8>| AudioFrame::new(data.into(), AudioFrameOptions::default());
        let quiet = frame(vec![0; block.len()])?;
        assert!(vad.process(&quiet, "idle")?.is_none());
        let pcm = frame(block.to_vec())?;
        let event = vad.process(&pcm, "caller")?;
        let other_frame = if first.is_some() { &quiet } else { &pcm };
        let other = vad.process(other_frame, "reset-during-speech")?;
        if let Some(event) = event {
            let end = index * 640 + block.len();
            let bytes = event.audio_bytes.as_deref().ok_or("missing turn audio")?;
            assert_eq!(bytes, &audio[end - bytes.len()..end]);
            match event.r#type {
                VadEventType::SpeechStart => {
                    assert!(first.replace(end - bytes.len()).is_none());
                    assert!(bytes.len() > block.len());
                    assert_eq!(
                        other.as_ref().map(|e| e.r#type),
                        Some(VadEventType::SpeechStart)
                    );
                    vad.reset("reset-during-speech");
                }
                VadEventType::SpeechEnd => {
                    assert_eq!(Some(end - bytes.len()), first);
                    assert!(last.replace(end).is_none());
                    assert!(event.duration_ms.unwrap_or_default() >= 250.0);
                }
                VadEventType::Silence | VadEventType::AudioLevel => panic!("unexpected VAD event"),
            }
        }
        if let Some(other) = other {
            assert_eq!(other.r#type, VadEventType::SpeechStart);
        }
    }
    assert!(first.is_some() && last.is_some());
    let whole = AudioFrame::new(audio.into(), AudioFrameOptions::default())?;
    let onset = vad
        .process(&whole, "large-frame")?
        .ok_or("missed speech inside one PCM frame")?;
    assert_eq!(onset.r#type, VadEventType::SpeechStart);
    assert_eq!(onset.audio_bytes, Some(whole.data));
    vad.close();
    let silence = AudioFrame::new(vec![0; 640].into(), AudioFrameOptions::default())?;
    assert!(vad.process(&silence, "caller").is_err());
    Ok(())
}

//! Isolate an enrolled speaker through RoomKit's per-stream denoiser interface.
use roomkit::{
    ChannelError,
    voice::{AudioFrame, AudioFrameOptions, pipeline::DenoiserProvider},
};
use roomkit_providers_sherpa_onnx::SherpaOnnxDenoiserProvider;
use sherpa_onnx::Wave;
use std::{
    env,
    path::{Path, PathBuf},
};

#[test]
fn incompatible_voxlock_weights_are_rejected_before_loading_native_code() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("voxlock_enroll.onnx"), b"not a model").unwrap();
    let result = SherpaOnnxDenoiserProvider::voxlock(dir.path(), None);
    assert!(result.unwrap_err().to_string().contains("SHA-256 mismatch"));
}

fn speech(file: &Path) -> Result<Vec<u8>, ChannelError> {
    let wave = Wave::read(file.to_str().ok_or("invalid fixture path")?).ok_or("missing fixture")?;
    assert_eq!(wave.sample_rate(), 16_000);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the normalized WAV samples fit PCM16"
    )]
    Ok(wave
        .samples()
        .iter()
        .map(|v| (v.clamp(-1.0, 1.0) * 32767.0) as i16)
        .flat_map(i16::to_le_bytes)
        .collect())
}

fn render(
    provider: &SherpaOnnxDenoiserProvider,
    stream: &str,
    pcm: &[u8],
) -> Result<Vec<u8>, ChannelError> {
    let mut out = Vec::with_capacity(pcm.len());
    for data in pcm.chunks(638) {
        let input = AudioFrame::new(data.to_vec().into(), AudioFrameOptions::default())?;
        let output = provider.process(&input, stream)?;
        assert_eq!(output.data.len(), data.len());
        out.extend_from_slice(&output.data);
    }
    Ok(out)
}

fn power(pcm: &[u8]) -> f64 {
    pcm.as_chunks::<2>()
        .0
        .iter()
        .map(|s| f64::from(i16::from_le_bytes(*s)).powi(2))
        .sum()
}

#[test]
#[ignore = "requires VOXLOCK_MODEL_DIR and VOXLOCK_TEST_WAVS (official speech enhancement test_wavs)"]
fn the_enrolled_speaker_survives_while_a_second_voice_is_attenuated() -> Result<(), ChannelError> {
    let dir = PathBuf::from(env::var("VOXLOCK_MODEL_DIR")?);
    let samples = PathBuf::from(env::var("VOXLOCK_TEST_WAVS")?);
    let voice = samples.join("zh-voice-sample-f.wav");
    let target = speech(&voice)?;
    let other = speech(&samples.join("zh-voice-sample-m.wav"))?;
    let quiet = vec![0; 32_000];
    for reference in [None, Some(voice.as_path())] {
        let provider = SherpaOnnxDenoiserProvider::voxlock(&dir, reference)?;
        let first = render(&provider, "mic", &target)?;
        for _ in 0..2 {
            render(&provider, "mic", &target)?;
        }
        render(&provider, "mic", &quiet)?;
        let kept = render(&provider, "mic", &target)?;
        render(&provider, "mic", &quiet)?;
        let rejected = render(&provider, "mic", &other)?;
        let gain = power(&kept) / power(&target);
        let background = power(&rejected) / power(&other);
        assert!(
            gain > 0.1 && background < gain / 10.0,
            "target {gain}, other {background}"
        );
        // A second microphone and a recycled stream both start with fresh native state.
        assert_eq!(first, render(&provider, "second", &target)?);
        provider.reset("mic");
        assert_eq!(first, render(&provider, "mic", &target)?);
    }
    Ok(())
}

#[test]
#[ignore = "requires VOXLOCK_MODEL_DIR"]
fn a_short_explicit_reference_is_rejected_instead_of_learning_a_different_voice()
-> Result<(), ChannelError> {
    let file = tempfile::NamedTempFile::new()?;
    let path = file.path().to_str().ok_or("invalid fixture path")?;
    assert!(sherpa_onnx::write(path, &vec![0.0; 16_000], 16_000));
    let result =
        SherpaOnnxDenoiserProvider::voxlock(env::var("VOXLOCK_MODEL_DIR")?, Some(file.path()));
    assert!(result.unwrap_err().to_string().contains("three seconds"));
    Ok(())
}

#[test]
#[ignore = "requires VOXLOCK_MODEL_DIR and VOXLOCK_TEST_WAVS"]
fn the_reference_selected_at_setup_is_used_even_when_another_speaker_talks_first()
-> Result<(), ChannelError> {
    let samples = PathBuf::from(env::var("VOXLOCK_TEST_WAVS")?);
    let reference = tempfile::NamedTempFile::new()?;
    std::fs::copy(samples.join("zh-voice-sample-f.wav"), reference.path())?;
    let provider = SherpaOnnxDenoiserProvider::voxlock(
        env::var("VOXLOCK_MODEL_DIR")?,
        Some(reference.path()),
    )?;
    reference.close()?;
    let other = speech(&samples.join("zh-voice-sample-m.wav"))?;
    for mic in ["first", "second"] {
        let output = render(&provider, mic, &other)?;
        assert!(
            power(&output) < 0.2 * power(&other),
            "the first voice was passed through"
        );
    }
    Ok(())
}

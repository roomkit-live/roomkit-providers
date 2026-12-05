//! Exercise the model boundary, stream isolation and timing with a local fixture.
use roomkit::{
    ChannelError,
    voice::{AudioFrame, AudioFrameOptions, pipeline::DenoiserProvider},
};
use roomkit_providers_sherpa_onnx::SherpaOnnxDenoiserProvider;
use std::{env, fs};

#[test]
fn an_incompatible_file_is_rejected_before_entering_the_native_engine() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let result = SherpaOnnxDenoiserProvider::dpdfnet2(path);
    assert!(result.is_err_and(|e| e.to_string().contains("expected the dpdfnet2.onnx")));
}

#[test]
#[ignore = "requires DENOISE_MODEL and DENOISE_TEST_PCM (noisy speech, 16 kHz mono s16le)"]
fn native_speech_preserves_frame_timing_and_isolates_streams() -> Result<(), ChannelError> {
    let denoiser = SherpaOnnxDenoiserProvider::dpdfnet2(env::var("DENOISE_MODEL")?)?;
    let speech = fs::read(env::var("DENOISE_TEST_PCM")?)?;
    assert!(speech.len() > 3200 && speech.len().is_multiple_of(2));
    let mut output = Vec::new();
    let mut frames = Vec::new();
    for data in speech.chunks(614) {
        let frame = AudioFrame::new(data.to_vec().into(), AudioFrameOptions::default())?;
        let a = denoiser.process(&frame, "one")?;
        let b = denoiser.process(&frame, "two")?;
        assert_eq!(a, b);
        assert_eq!(a.metadata.get("noise_suppressed"), Some(&true.into()));
        assert_eq!(a.data.len(), data.len());
        frames.push(a.data.clone());
        output.extend_from_slice(&a.data);
    }
    assert_ne!(output, speech);
    assert!(
        output
            .as_chunks::<2>()
            .0
            .iter()
            .any(|s| i16::from_le_bytes(*s).unsigned_abs() > 256)
    );
    denoiser.reset("one");
    for (input, expected) in speech.chunks(614).zip(frames) {
        let f = AudioFrame::new(input.to_vec().into(), AudioFrameOptions::default())?;
        assert_eq!(denoiser.process(&f, "one")?.data, expected);
    }
    denoiser.reset("one");
    denoiser.reset("two");
    verify_silence_tail(&denoiser, &speech)?;
    let frame = AudioFrame::new(
        speech.into(),
        AudioFrameOptions {
            sample_rate: 48000,
            ..Default::default()
        },
    )?;
    assert_eq!(denoiser.process(&frame, "one")?, frame);
    denoiser.close();
    Ok(())
}

fn verify_silence_tail(
    denoiser: &SherpaOnnxDenoiserProvider,
    speech: &[u8],
) -> Result<(), ChannelError> {
    // Cut the input inside a loud word so the model still holds audible samples.
    let (loudest, _) = speech
        .as_chunks::<640>()
        .0
        .iter()
        .enumerate()
        .max_by_key(|(_, block)| {
            block
                .as_chunks::<2>()
                .0
                .iter()
                .map(|s| i64::from(i16::from_le_bytes(*s)).pow(2))
                .sum::<i64>()
        })
        .ok_or("expected at least one 20 ms speech frame")?;
    for data in speech.as_chunks::<640>().0.iter().take(loudest + 1) {
        let f = AudioFrame::new(data.to_vec().into(), AudioFrameOptions::default())?;
        denoiser.process(&f, "one")?;
        denoiser.process(&f, "two")?;
    }
    let quiet = vec![0u8; 16_000];
    let silence = AudioFrame::new(quiet.clone().into(), AudioFrameOptions::default())?;
    let together = denoiser.process(&silence, "one")?;
    let mut separate = Vec::new();
    for bytes in quiet.chunks(640) {
        let f = AudioFrame::new(bytes.to_vec().into(), AudioFrameOptions::default())?;
        separate.extend_from_slice(&denoiser.process(&f, "two")?.data);
    }
    assert!(separate.iter().any(|&sample| sample != 0));
    assert_eq!(together.data.as_ref(), separate);
    Ok(())
}

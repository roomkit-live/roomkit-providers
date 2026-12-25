//! Exercise the published models, stream isolation and timing with a local recording.
use roomkit::{
    ChannelError,
    voice::{AudioFrame, AudioFrameOptions, pipeline::DenoiserProvider},
};
use roomkit_providers_nearfield::NearfieldDenoiserProvider;
use std::{env, fs, path::Path};

#[test]
fn another_file_is_rejected_before_entering_the_native_runtime() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let fast = NearfieldDenoiserProvider::fast(&path).unwrap_err();
    assert!(fast.to_string().contains("expected nearfield-v2.3.1.onnx"));
    let best = NearfieldDenoiserProvider::best(&path).unwrap_err();
    assert!(
        best.to_string()
            .contains("expected nearfield-v2.3-best.onnx")
    );
    let missing = NearfieldDenoiserProvider::fast("missing.onnx").unwrap_err();
    assert!(missing.to_string().contains("cannot open missing.onnx"));
}

fn frame(pcm: &[u8]) -> Result<AudioFrame, ChannelError> {
    Ok(AudioFrame::new(
        pcm.to_vec().into(),
        AudioFrameOptions::default(),
    )?)
}

fn samples(pcm: &[u8]) -> impl Iterator<Item = f64> + '_ {
    pcm.as_chunks::<2>()
        .0
        .iter()
        .map(|&bytes| f64::from(i16::from_le_bytes(bytes)))
}

#[test]
#[ignore = "requires NEARFIELD_MODELS (a directory with both exports) and DENOISE_TEST_PCM (speech, 16 kHz mono s16le)"]
fn published_models_keep_the_caller_in_time_and_isolate_streams() -> Result<(), ChannelError> {
    let models = env::var("NEARFIELD_MODELS")?;
    let models = Path::new(&models);
    let speech = fs::read(env::var("DENOISE_TEST_PCM")?)?;
    assert!(speech.len() > 64_000 && speech.len().is_multiple_of(2));
    for (denoiser, delay_ms) in [
        (
            NearfieldDenoiserProvider::fast(models.join("nearfield-v2.3.1.onnx"))?,
            48,
        ),
        (
            NearfieldDenoiserProvider::best(models.join("nearfield-v2.3-best.onnx"))?,
            80,
        ),
    ] {
        assert_eq!(denoiser.delay_ms(), delay_ms);
        let mut output = Vec::new();
        for (index, data) in speech.chunks(640).enumerate() {
            let one = denoiser.process(&frame(data)?, "one")?;
            assert_eq!(one.metadata.get("noise_suppressed"), Some(&true.into()));
            assert_eq!(one.data.len(), data.len());
            output.extend_from_slice(&one.data);
            // A second microphone in between changes nothing for the first.
            if index % 3 == 0 {
                denoiser.process(&frame(&vec![7; 614])?, "two")?;
            }
        }
        // The isolated voice follows the microphone at the announced delay.
        let shift = usize::try_from(delay_ms)? * 32;
        let kept = output.get(shift..).ok_or("recording too short")?;
        let (mut cross, mut before, mut after) = (0.0, 0.0, 0.0);
        for (x, y) in samples(&speech).zip(samples(kept)) {
            cross += x * y;
            before += x * x;
            after += y * y;
        }
        let similarity = cross / (before * after).sqrt();
        assert!(similarity > 0.9, "similarity {similarity}");

        // The same microphone audio in other blocks, after a reset, sounds the same.
        denoiser.reset("one");
        let mut again = Vec::new();
        for data in speech.chunks(614) {
            again.extend_from_slice(&denoiser.process(&frame(data)?, "one")?.data);
        }
        assert_eq!(again.len(), output.len());
        for (x, y) in samples(&output).zip(samples(&again)) {
            assert!((x - y).abs() <= 8.0);
        }
        if let Ok(directory) = env::var("DENOISE_TEST_OUTPUT") {
            fs::write(
                Path::new(&directory).join(format!("{delay_ms}ms.pcm")),
                &output,
            )?;
        }

        let wideband = AudioFrame::new(
            speech.clone().into(),
            AudioFrameOptions {
                sample_rate: 48_000,
                ..Default::default()
            },
        )?;
        assert_eq!(denoiser.process(&wideband, "one")?, wideband);
        denoiser.close();
        let after_close = frame(&speech)?;
        assert_eq!(denoiser.process(&after_close, "one")?, after_close);
    }
    Ok(())
}

//! Offline per-speaker decoding of a mixed mono recording.
use parakeet_rs::{ExecutionConfig, MultitalkerTDT};
use roomkit::ChannelError;
// Link the same native ONNX Runtime as the streaming diarization stage.
use roomkit_providers_nemotron as _;
use std::{env, path::Path};

pub(super) fn transcribe(path: &Path) -> Result<(), ChannelError> {
    let mut wav = hound::WavReader::open(path)?;
    let spec = wav.spec();
    if spec.sample_rate != 16_000
        || spec.channels != 1
        || spec.bits_per_sample != 16
        || spec.sample_format != hound::SampleFormat::Int
    {
        return Err("Multitalker TDT expects a mono PCM16 WAV at 16 kHz".into());
    }
    let audio = wav
        .samples::<i16>()
        .map(|s| s.map(|s| f32::from(s) / 32768.0))
        .collect::<Result<Vec<_>, _>>()?;
    let root = crate::model_cache()?;
    let diar = env::var_os("NEMOTRON_DIAR_MODEL").map_or_else(
        || root.join("nemotron-3-diarization/nemotron3_diar_v3.onnx"),
        Into::into,
    );
    let cpu = ExecutionConfig::default()
        .with_environment(parakeet_rs::ort::init().build()?)
        .with_intra_threads(4)
        .with_inter_threads(1);
    let mut model =
        MultitalkerTDT::from_pretrained(root.join("multitalker-tdt-0.6b-v3"), diar, Some(cpu))?;
    println!("Parakeet Multitalker TDT | local CPU | per-speaker transcript");
    for turn in model.transcribe(&audio, spec.sample_rate, spec.channels)? {
        let label = ('A'..='H')
            .nth(turn.speaker_id)
            .ok_or("unexpected Nemotron speaker index")?;
        println!(
            "[{:.2}–{:.2} s] Speaker {label}: {}",
            turn.start, turn.end, turn.text
        );
    }
    Ok(())
}

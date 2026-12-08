//! Select the local per-speaker recognizer for microphone and file examples.
use roomkit::{
    ChannelError,
    voice::{AudioChunk, SttAudio, SttProvider},
};
use roomkit_providers_nemotron::ParakeetMultitalkerStt;
use std::{env, path::Path, time::Duration};

pub(super) fn provider() -> Result<ParakeetMultitalkerStt, ChannelError> {
    let root = roomkit_providers_local_models::default_models_dir()?;
    let diar = env::var_os("NEMOTRON_DIAR_MODEL").map_or_else(
        || root.join("nemotron-3-diarization/nemotron3_diar_v3.onnx"),
        Into::into,
    );
    ParakeetMultitalkerStt::new(root.join("multitalker-tdt-0.6b-v3"), diar)
}

pub(super) async fn transcribe(path: &Path) -> Result<(), ChannelError> {
    let mut wav = hound::WavReader::open(path)?;
    let spec = wav.spec();
    if spec.sample_rate != 16_000
        || spec.channels != 1
        || spec.bits_per_sample != 16
        || spec.sample_format != hound::SampleFormat::Int
    {
        return Err("Multitalker TDT expects a mono PCM16 WAV at 16 kHz".into());
    }
    let mut audio = Vec::new();
    for sample in wav.samples::<i16>() {
        audio.extend_from_slice(&sample?.to_le_bytes());
    }
    let result = provider()?
        .transcribe(SttAudio::Chunk(AudioChunk::new(audio.into())), None)
        .await?;
    println!("Parakeet Multitalker TDT | local CPU | per-speaker transcript");
    for turn in result.segments {
        println!(
            "[{:.2}–{:.2} s] Speaker {}: {}",
            file_seconds(turn.start_ms)?,
            file_seconds(turn.end_ms)?,
            turn.speaker.as_deref().unwrap_or("?"),
            turn.text
        );
    }
    Ok(())
}

fn file_seconds(offset_ms: Option<i64>) -> Result<f64, ChannelError> {
    let millis = u64::try_from(offset_ms.ok_or("missing file timestamp")?)?;
    Ok(Duration::from_millis(millis).as_secs_f64())
}

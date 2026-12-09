//! Compare the outbound pipeline taps on the same local synthesis.
use super::output_gain::Gain;
use roomkit::{
    Channel, ChannelError, VoiceChannel, VoiceChannelOptions,
    model::{ChannelBinding, ChannelId, ChannelType, ParticipantId, RoomId},
    voice::{
        VoiceSession, VoiceSessionOptions,
        pipeline::{AudioPipelineConfig, PipelineDebugTaps},
    },
};
use roomkit_realtime::MockRealtimeTransport;
use std::{fs::File, io::BufWriter, path::Path, sync::Arc};

pub(super) async fn run(path: &Path) -> Result<(), ChannelError> {
    if let Some(dir) = super::capture::take_directory()? {
        compare(&dir, path).await?;
        println!("Playback WAVs | {}", dir.display());
        Ok(())
    } else {
        let temporary = tempfile::tempdir()?;
        compare(temporary.path(), path).await
    }
}

async fn compare(dir: &Path, path: &Path) -> Result<(), ChannelError> {
    let taps = PipelineDebugTaps {
        output_dir: dir
            .to_str()
            .ok_or("capture directory must be UTF-8")?
            .to_owned(),
        stages: vec!["outbound_raw".into(), "outbound_final".into()],
        ..Default::default()
    };
    let output = Arc::new(MockRealtimeTransport::new());
    let id = ChannelId::new("voice")?;
    let room = RoomId::new("comparison")?;
    let voice: VoiceChannel = VoiceChannel::new(
        id.clone(),
        VoiceChannelOptions {
            backend: Some(Arc::<MockRealtimeTransport>::clone(&output)),
            tts: Some(super::local_tts::open("pocket")?),
            pipeline: Some(AudioPipelineConfig {
                postprocessors: vec![Arc::new(Gain::from_db(-6.)?)],
                debug_taps: Some(taps),
                ..Default::default()
            }),
            ..Default::default()
        },
    )?;
    let session = Arc::new(VoiceSession::new(
        "headset".into(),
        room.clone(),
        ParticipantId::new("listener")?,
        id.clone(),
        VoiceSessionOptions::default(),
    ));
    let binding = ChannelBinding::new(id, room.clone(), ChannelType::VOICE);
    voice.bind_session(Arc::clone(&session), &room, binding)?;
    let sentence =
        std::env::var("VOICE_GREETING").unwrap_or_else(|_| super::local_tts::SAMPLE_TEXT.into());
    let result = voice.say(&session, &sentence, None).await;
    voice.close().await;
    result?;
    let (rate, before) = read_track(&dir.join("headset_06_outbound_raw.wav"))?;
    let (final_rate, after) = read_track(&dir.join("headset_07_outbound_final.wav"))?;
    let sent: Vec<_> = output
        .sent_audio()
        .into_iter()
        .flat_map(|(_, bytes)| bytes)
        .collect();
    if final_rate != rate || sent != after {
        return Err("playback differs from the recorded output".into());
    }
    write_comparison(path, rate, &before, &after)
}

fn read_track(path: &Path) -> Result<(u32, Vec<u8>), ChannelError> {
    let mut reader = hound::WavReader::open(path)?;
    let spec = reader.spec();
    if spec.channels != 1
        || spec.bits_per_sample != 16
        || spec.sample_format != hound::SampleFormat::Int
    {
        return Err("expected mono PCM16".into());
    }
    let samples = reader.samples::<i16>().collect::<Result<Vec<_>, _>>()?;
    Ok((
        spec.sample_rate,
        samples.into_iter().flat_map(i16::to_le_bytes).collect(),
    ))
}

fn write_comparison(
    path: &Path,
    rate: u32,
    before: &[u8],
    after: &[u8],
) -> Result<(), ChannelError> {
    if before.is_empty() || before.len() != after.len() {
        return Err("incomplete playback audio".into());
    }
    let ratio = 10.0 * (energy(after) / energy(before)).log10();
    if !ratio.is_finite() || (ratio + 6.0).abs() > 0.1 {
        return Err(format!("expected -6 dB, measured {ratio} dB").into());
    }
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut wav = hound::WavWriter::new(BufWriter::new(File::create_new(path)?), spec)?;
    for sample in samples(before)
        .chain(std::iter::repeat_n(0, rate as usize))
        .chain(samples(after))
    {
        wav.write_sample(sample)?;
    }
    wav.finalize()?;
    println!(
        "Original, one second of silence, then processed speech ({ratio:.2} dB) | {}",
        path.display()
    );
    Ok(())
}
fn samples(bytes: &[u8]) -> impl Iterator<Item = i16> + '_ {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(i16::from_le_bytes)
}
fn energy(bytes: &[u8]) -> f64 {
    samples(bytes).map(|s| f64::from(s).powi(2)).sum()
}

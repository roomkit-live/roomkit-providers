//! Play the same synthesis twice in a WAV, with a pause before the attenuated copy.
use super::output_gain::Gain;
use roomkit::{
    ChannelError, VoiceChannel, VoiceChannelOptions,
    model::{ChannelId, ParticipantId, RoomId},
    voice::{
        AudioFrame, AudioPostProcessor, VoiceSession, VoiceSessionOptions,
        pipeline::AudioPipelineConfig,
    },
};
use roomkit_realtime::MockRealtimeTransport;
use std::{
    fs::File,
    io::BufWriter,
    path::Path,
    sync::{Arc, Mutex},
};

#[derive(Debug, Default)]
struct Original(Mutex<Option<(u32, Vec<u8>)>>);
impl AudioPostProcessor for Original {
    fn name(&self) -> &'static str {
        "Original"
    }
    fn process(&self, frame: &AudioFrame, _: &str) -> Result<AudioFrame, ChannelError> {
        if frame.channels != 1 || frame.sample_width != 2 {
            return Err("expected mono PCM16".into());
        }
        let mut source = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (rate, bytes) = source.get_or_insert_with(|| (frame.sample_rate, Vec::new()));
        if *rate != frame.sample_rate {
            return Err("sample rate changed".into());
        }
        bytes.extend_from_slice(&frame.data);
        Ok(frame.clone())
    }
}

pub(super) async fn run(path: &Path) -> Result<(), ChannelError> {
    use roomkit::Channel;
    let tts = super::local_tts::open("pocket")?;
    let original = Arc::new(Original::default());
    let output = Arc::new(MockRealtimeTransport::new());
    let id = ChannelId::new("voice")?;
    let voice: VoiceChannel = VoiceChannel::new(
        id.clone(),
        VoiceChannelOptions {
            backend: Some(Arc::<MockRealtimeTransport>::clone(&output)),
            tts: Some(tts),
            pipeline: Some(AudioPipelineConfig {
                postprocessors: vec![
                    Arc::<Original>::clone(&original),
                    Arc::new(Gain::from_db(-6.)?),
                ],
                ..Default::default()
            }),
            ..Default::default()
        },
    )?;
    let session = VoiceSession::new(
        "headset".into(),
        RoomId::new("comparison")?,
        ParticipantId::new("listener")?,
        id,
        VoiceSessionOptions::default(),
    );
    let sentence =
        std::env::var("VOICE_GREETING").unwrap_or_else(|_| super::local_tts::SAMPLE_TEXT.into());
    let result = voice.say(&session, &sentence, None).await;
    voice.close().await;
    result?;
    let (rate, before) = original
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
        .ok_or("no synthesized audio")?;
    let after: Vec<_> = output
        .sent_audio()
        .into_iter()
        .flat_map(|(_, bytes)| bytes)
        .collect();
    write_comparison(path, rate, &before, &after)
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

//! Record the example's reusable speaker reference without starting a conversation.
use bytes::Bytes;
use roomkit::{
    ChannelError,
    voice::{AudioCaptureSource, CaptureOptions, CaptureSubscribeOptions},
};
use roomkit_providers_local_audio::LocalMicSource;
use std::{
    env, fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::sync::mpsc;

const PASSAGE: &str = "Ce matin, je prends le temps de parler calmement. La fenêtre est ouverte et je regarde les nuages passer dans le ciel.";
const SECONDS: usize = 8;

pub(super) fn saved_path() -> Option<PathBuf> {
    env::home_dir()
        .filter(|home| home.is_absolute())
        .map(|home| home.join("roomkit-audio/references/voxlock.wav"))
}

pub(super) async fn run() -> Result<(), ChannelError> {
    let path = saved_path().ok_or("cannot locate the home directory for the VoxLock voice")?;
    let rate = super::device::input_rate()?;
    let mic = LocalMicSource::new(
        CaptureOptions {
            sample_rate: rate,
            ..CaptureOptions::default()
        },
        super::device::input_device(),
    )?;
    let pcm = record(&mic).await?;
    save(&path, rate, &pcm)?;
    println!(
        "Saved VoxLock voice to {}. Start a conversation with DENOISE=voxlock.",
        path.display()
    );
    Ok(())
}

async fn record(mic: &dyn AudioCaptureSource) -> Result<Vec<i16>, ChannelError> {
    let (send, frames) = mpsc::unbounded_channel();
    let subscription = mic.subscribe(
        Arc::new(move |frame| {
            drop(send.send(frame.data.clone()));
        }),
        CaptureSubscribeOptions::default(),
    )?;
    mic.start()?;
    println!(
        "Microphone ready. Read aloud on your own for about eight seconds. Press Ctrl+C to cancel.\n\n{PASSAGE}\n"
    );
    let captured = tokio::select! {
        result = collect(frames, mic.sample_rate()) => result,
        () = tokio::time::sleep(Duration::from_secs(30)) => Err("No usable microphone input within 30 seconds. Check the input and run --enrol again.".into()),
        result = tokio::signal::ctrl_c() => result.map_err(Into::into).and(Err("Enrollment cancelled.".into())),
    };
    subscription.unsubscribe();
    mic.stop();
    captured
}

async fn collect(
    mut frames: mpsc::UnboundedReceiver<Bytes>,
    rate: u32,
) -> Result<Vec<i16>, ChannelError> {
    let rate = usize::try_from(rate)?;
    let limit = SECONDS * rate;
    let mut pcm = Vec::with_capacity(limit);
    let mut audible = 0;
    while let Some(frame) = frames.recv().await {
        let samples = frame.as_chunks::<2>().0;
        let active = has_sound(samples);
        if pcm.is_empty() && !active {
            continue;
        }
        let count = samples.len().min(limit - pcm.len());
        if active {
            audible += count;
        }
        pcm.extend(samples.iter().take(count).map(|&s| i16::from_le_bytes(s)));
        if pcm.len() == limit {
            if audible < 3 * rate {
                return Err(
                    "Too little audible input. Run --enrol again and read the whole passage aloud."
                        .into(),
                );
            }
            return Ok(pcm);
        }
    }
    Err("microphone disconnected during enrollment".into())
}

fn has_sound(samples: &[[u8; 2]]) -> bool {
    let energy: u64 = samples
        .iter()
        .map(|&s| u64::from(i16::from_le_bytes(s).unsigned_abs()).pow(2))
        .sum();
    !samples.is_empty() && energy >= 120 * 120 * samples.len() as u64
}

fn save(path: &Path, rate: u32, pcm: &[i16]) -> Result<(), ChannelError> {
    let parent = path.parent().ok_or("missing enrollment directory")?;
    let mut dir = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut dir, 0o700);
    dir.recursive(true).create(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::new(temp.as_file_mut(), spec)?;
    for &sample in pcm {
        writer.write_sample(sample)?;
    }
    writer.finalize()?;
    temp.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(value: i16) -> Bytes {
        Bytes::from(value.to_le_bytes().repeat(320))
    }

    #[tokio::test]
    async fn saves_a_contiguous_reference_with_pauses_after_the_first_sound() {
        let (tx, frames) = mpsc::unbounded_channel();
        for (value, blocks) in [(0, 100), (420, 75), (0, 100), (650, 225)] {
            for _ in 0..blocks {
                tx.send(block(value)).unwrap();
            }
        }
        drop(tx);
        let pcm = collect(frames, 16_000).await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("references/voxlock.wav");
        save(&path, 16_000, &pcm).unwrap();
        let mut wav = hound::WavReader::open(&path).unwrap();
        assert_eq!(wav.duration(), 128_000);
        assert_eq!(wav.spec().sample_rate, 16_000);
        let expected: Vec<_> = [(420_i16, 24_000), (0, 32_000), (650, 72_000)]
            .into_iter()
            .flat_map(|(v, n)| std::iter::repeat_n(v, n))
            .collect();
        assert_eq!(
            wav.samples::<i16>().collect::<Result<Vec<_>, _>>().unwrap(),
            expected
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(path).unwrap().permissions().mode() & 0o077, 0);
        }
    }

    #[tokio::test]
    async fn a_short_sound_followed_by_silence_is_rejected() {
        let (tx, frames) = mpsc::unbounded_channel();
        tx.send(block(700)).unwrap();
        for _ in 0..400 {
            tx.send(block(0)).unwrap();
        }
        drop(tx);
        assert!(
            collect(frames, 16_000)
                .await
                .unwrap_err()
                .to_string()
                .contains("Too little")
        );
    }
}

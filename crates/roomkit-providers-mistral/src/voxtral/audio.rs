//! Keep the resampler scoped to an input stream, including its filter tail.
use super::{AudioChunk, Result, SttAudio};
use reqwest::multipart::{Form, Part};
use roomkit::voice::{
    AudioFrame, AudioFrameOptions,
    pipeline::{ResamplerProvider, SincResamplerProvider},
};
use roomkit_ai::image::{ParseDataUriOptions, parse_data_uri};
use roomkit_providers_speech::pcm_wav;

pub(super) fn frame(c: AudioChunk) -> Result<AudioFrame> {
    if !matches!(c.format.as_str(), "pcm" | "pcm_s16le") {
        return Err("Voxtral expects PCM16 audio".into());
    }
    Ok(AudioFrame::new(
        c.data,
        AudioFrameOptions {
            sample_rate: c.sample_rate,
            channels: c.channels,
            ..Default::default()
        },
    )?)
}

pub(super) struct Pcm {
    pub(super) rate: u32,
    source: u32,
    converter: SincResamplerProvider,
    padding: usize,
}
impl Pcm {
    pub(super) fn new(source: u32) -> Result<Self> {
        let rate = match source {
            8000 | 16000 | 22050 | 24000 | 44100 | 48000 => source,
            _ => 16000,
        };
        let converter = SincResamplerProvider::default();
        let padding = if rate == source {
            0
        } else {
            filter_padding(&converter, source, rate)?
        };
        Ok(Self {
            rate,
            source,
            converter,
            padding,
        })
    }

    fn aligned(&mut self, mut frame: AudioFrame) -> AudioFrame {
        let skip = frame.data.len().min(self.padding);
        self.padding -= skip;
        frame.data = frame.data.slice(skip..);
        frame
    }

    pub(super) fn push(&mut self, input: &AudioFrame) -> Result<AudioFrame> {
        if input.sample_rate != self.source {
            return Err("Voxtral audio changed sample rate".into());
        }
        let frame = self.converter.resample(input, self.rate, 1, 2, "voxtral")?;
        Ok(self.aligned(frame))
    }
    pub(super) fn flush(&mut self) -> Result<Option<AudioFrame>> {
        let tail = self.converter.flush(self.rate, 1, 2, "voxtral")?;
        Ok(tail.map(|frame| self.aligned(frame)))
    }
}

// The resampler emits leading padding and returns delayed speech at flush.
// Measure the padding once per non-native rate without depending on the
// kernel size. A single sample takes ceil(target/source) output samples.
fn filter_padding(converter: &SincResamplerProvider, source: u32, rate: u32) -> Result<usize> {
    let probe = AudioFrame::new(
        vec![0; 2].into(),
        AudioFrameOptions {
            sample_rate: source,
            ..Default::default()
        },
    )?;
    let start = converter.resample(&probe, rate, 1, 2, "probe")?;
    let tail = converter
        .flush(rate, 1, 2, "probe")?
        .map_or(0, |frame| frame.data.len());
    Ok((start.data.len() + tail).saturating_sub(2 * usize::try_from(rate.div_ceil(source))?))
}

pub(super) fn upload(form: Form, audio: SttAudio) -> Result<Form> {
    let input = match audio {
        SttAudio::Content(c) if c.url.starts_with("data:") => {
            let (mime, data) = parse_data_uri(
                &c.url,
                ParseDataUriOptions {
                    fallback_mime: Some(c.mime_type),
                },
            )?;
            let ext = match mime.as_str() {
                "audio/mpeg" => "mp3",
                "audio/ogg" => "ogg",
                "audio/wav" | "audio/x-wav" => "wav",
                "audio/mp4" => "m4a",
                "audio/flac" => "flac",
                "audio/opus" => "opus",
                "audio/webm" => "webm",
                _ => "bin",
            };
            return Ok(form.part(
                "file",
                Part::bytes(data)
                    .file_name(format!("audio.{ext}"))
                    .mime_str(&mime)?,
            ));
        }
        SttAudio::Content(c) => {
            if !c.url.starts_with("https://") && !c.url.starts_with("http://") {
                return Err("unsupported Voxtral recording URL".into());
            }
            return Ok(form.text("file_url", c.url));
        }
        SttAudio::Frame(f) => f,
        SttAudio::Chunk(c) => frame(c)?,
    };
    if input.data.is_empty() {
        return Err("empty Voxtral recording".into());
    }
    let mut pcm = Pcm::new(input.sample_rate)?;
    let mut bytes = pcm.push(&input)?.data.to_vec();
    if let Some(tail) = pcm.flush()? {
        bytes.extend_from_slice(&tail.data);
    }
    let wave = Part::bytes(pcm_wav(&bytes, pcm.rate)?)
        .file_name("audio.wav")
        .mime_str("audio/wav")?;
    Ok(form.part("file", wave))
}

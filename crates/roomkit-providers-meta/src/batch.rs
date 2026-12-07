use super::{
    Duration, MetaSttMode, MetaSttProvider,
    audio::Pcm,
    protocol::{label, offset, transcript},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::multipart::{Form, Part};
use roomkit::{
    ChannelError,
    voice::{AudioChunk, SpeakerSegment, SttAudio, SttProvider, TranscriptionResult},
};
use serde_json::Value;
use std::io::Cursor;

const LIMIT: usize = 32_000_000;
impl MetaSttProvider {
    pub(super) async fn batch(&self, audio: SttAudio) -> Result<TranscriptionResult, ChannelError> {
        let wav = wav(audio)?;
        let mode = if self.supports_diarization() {
            MetaSttMode::Diarization
        } else {
            MetaSttMode::PushToTalk
        };
        let mut setup = self.config.fields(mode);
        setup.insert("audioEncoding".into(), "WAV".into());
        let form = Form::new()
            .part(
                "request",
                Part::text(Value::Object(setup).to_string()).mime_str("application/json")?,
            )
            .part(
                "audio",
                Part::bytes(wav)
                    .file_name("audio.wav")
                    .mime_str("audio/wav")?,
            );
        let client = self
            .http
            .get_or_try_init(|| async {
                let tls = tokio::task::spawn_blocking(roomkit_providers_http::tls_config).await??;
                Ok::<_, ChannelError>(
                    reqwest::Client::builder()
                        .tls_backend_preconfigured(tls)
                        .timeout(Duration::from_secs(self.config.timeout_s.into()))
                        .redirect(reqwest::redirect::Policy::none())
                        .build()?,
                )
            })
            .await?;
        let url = format!(
            "{}/asr/transcribe",
            self.config.base_url.trim_end_matches('/')
        );
        let reply = client
            .post(url)
            .bearer_auth(&self.config.api_key)
            .multipart(form)
            .send()
            .await?
            .error_for_status()?
            .json::<Value>()
            .await?;
        if !reply.is_object() {
            return Err("Meta returned an invalid transcript".into());
        }
        let mut result =
            TranscriptionResult::new(transcript(reply.get("transcript").unwrap_or(&Value::Null))?);
        if self.supports_diarization() {
            if let Some(turns) = reply.get("turns").filter(|v| !v.is_null()) {
                for t in turns.as_array().ok_or("invalid Meta turns")? {
                    if !t.is_object() {
                        return Err("invalid Meta turn".into());
                    }
                    let segment = SpeakerSegment {
                        speaker: label(&t["speaker"])?,
                        text: transcript(&t["transcript"])?.into(),
                        start_ms: offset(&t["startMs"])?,
                        end_ms: offset(&t["endMs"])?,
                    };
                    if !segment.text.is_empty() {
                        result.segments.push(segment);
                    }
                }
            }
            if result.segments.is_empty() && !result.text.is_empty() {
                result
                    .segments
                    .push(SpeakerSegment::new(None, result.text.clone()));
            }
        }
        Ok(result)
    }
}
fn wav(audio: SttAudio) -> Result<Vec<u8>, ChannelError> {
    let chunk = match audio {
        SttAudio::Chunk(c) => c,
        SttAudio::Frame(f) if f.sample_width == 2 => AudioChunk {
            sample_rate: f.sample_rate,
            channels: f.channels,
            ..AudioChunk::new(f.data)
        },
        SttAudio::Frame(_) => return Err("Meta STT expects PCM16 frames".into()),
        SttAudio::Content(c) => {
            let (mime, data) = c
                .url
                .split_once(',')
                .ok_or("Meta STT needs a WAV data URI")?;
            if !matches!(
                mime,
                "data:audio/wav;base64"
                    | "data:audio/x-wav;base64"
                    | "data:audio/wave;base64"
                    | "data:audio/vnd.wave;base64"
            ) || data.len() > LIMIT.div_ceil(3) * 4
            {
                return Err("expected a WAV data URI up to 32 MB".into());
            }
            let mut r = hound::WavReader::new(Cursor::new(STANDARD.decode(data)?))?;
            let spec = r.spec();
            if spec.sample_format != hound::SampleFormat::Int || spec.bits_per_sample != 16 {
                return Err("Meta STT expects PCM16 WAV".into());
            }
            let mut bytes = Vec::new();
            for s in r.samples::<i16>() {
                bytes.extend(s?.to_le_bytes());
            }
            AudioChunk {
                sample_rate: spec.sample_rate,
                channels: spec.channels,
                ..AudioChunk::new(bytes.into())
            }
        }
    };
    if chunk.sample_rate == 0
        || chunk.channels == 0
        || chunk.data.len() as u64
            > 600 * u64::from(chunk.sample_rate) * u64::from(chunk.channels) * 2
    {
        return Err("Meta STT supports up to ten minutes per clip".into());
    }
    let mut pcm = Pcm::new(chunk.sample_rate)?;
    let mut wav = Cursor::new(Vec::new());
    let mut writer = hound::WavWriter::new(
        &mut wav,
        hound::WavSpec {
            channels: 1,
            sample_rate: pcm.target,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for bytes in [pcm.push(chunk)?, pcm.flush()] {
        for &pair in bytes.as_chunks::<2>().0 {
            writer.write_sample(i16::from_le_bytes(pair))?;
        }
    }
    writer.finalize()?;
    Ok(wav.into_inner())
}

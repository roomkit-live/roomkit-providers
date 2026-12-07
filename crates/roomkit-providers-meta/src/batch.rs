use super::{
    Duration, MetaSttMode, MetaSttProvider,
    audio::Pcm,
    protocol::{label, offset, transcript},
};
use reqwest::multipart::{Form, Part};
use roomkit::{
    ChannelError,
    voice::{AudioChunk, SpeakerSegment, SttAudio, SttProvider, TranscriptionResult},
};
use roomkit_ai::image::{ParseDataUriOptions, parse_data_uri};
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
                let mut client = reqwest::Client::builder();
                if super::loopback(&url::Url::parse(&self.config.base_url)?) {
                    client = client.no_proxy();
                }
                Ok::<_, ChannelError>(
                    client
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
        let response = client
            .post(url)
            .bearer_auth(&self.config.api_key)
            .multipart(form)
            .send()
            .await?;
        let status = response.status();
        if !status.is_success() {
            let detail = response.json::<Value>().await.unwrap_or(Value::Null);
            return Err(super::MetaSttError::response(
                "Meta refused the audio upload",
                &detail,
                Some(status.as_u16()),
            ));
        }
        let reply = response.json::<Value>().await?;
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
        SttAudio::Frame(f) => AudioChunk {
            sample_rate: f.sample_rate,
            channels: f.channels,
            ..AudioChunk::new(super::audio::pcm16(f.data, f.sample_width)?)
        },
        SttAudio::Content(c) => decode_wav(&c.url, c.mime_type)?,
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

fn decode_wav(uri: &str, fallback: String) -> Result<AudioChunk, ChannelError> {
    if uri.len() > LIMIT * 3 + 128 {
        return Err("Meta STT supports WAV uploads up to 32 MB".into());
    }
    let (mime, data) = parse_data_uri(
        uri,
        ParseDataUriOptions {
            fallback_mime: Some(fallback),
        },
    )?;
    if !matches!(
        mime.as_str(),
        "audio/wav" | "audio/x-wav" | "audio/wave" | "audio/vnd.wave"
    ) || data.len() > LIMIT
    {
        return Err("expected a WAV data URI up to 32 MB".into());
    }
    let mut wav = hound::WavReader::new(Cursor::new(data))?;
    let spec = wav.spec();
    if spec.sample_format != hound::SampleFormat::Int
        || !matches!(spec.bits_per_sample, 8 | 16 | 32)
    {
        return Err("Meta STT expects 8, 16 or 32 bit integer PCM".into());
    }
    let mut bytes = Vec::new();
    for sample in wav.samples::<i32>() {
        let value = if spec.bits_per_sample == 8 {
            sample? << 8
        } else {
            sample? >> (spec.bits_per_sample - 16)
        };
        bytes.extend(i16::try_from(value)?.to_le_bytes());
    }
    Ok(AudioChunk {
        sample_rate: spec.sample_rate,
        channels: spec.channels,
        ..AudioChunk::new(bytes.into())
    })
}

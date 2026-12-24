//! Recording requests to the Interactions API.
use super::{GeminiSTTConfig, Result, Transcript, failed, invalid, transport, upload};
use crate::endpoint::KEY_HEADER;
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::{Client, Response, Url};
use roomkit::voice::{SttAudio, SttProvider, TranscriptionResult, VoiceFuture};
use roomkit_ai::image::{ParseDataUriOptions, parse_data_uri};
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};

/// Local paths are explicit. Audio content from the network cannot read a local file.
pub enum Recording {
    /// Trusted application path.
    Path(PathBuf),
    /// Decoded audio, inline data or an existing Gemini Files URI.
    Audio(SttAudio),
}
/// Batch recognizer for both dedicated transcription and multimodal models.
pub struct GeminiSTTProvider {
    pub(super) cfg: GeminiSTTConfig,
    pub(super) http: Client,
    pub(super) base: Url,
}
pub(super) fn inline(mime: &str, raw: &[u8]) -> Result<Value> {
    if raw.is_empty() {
        return Err(invalid("cannot transcribe empty audio"));
    }
    Ok(json!({"type":"audio","mime_type":mime,"data":STANDARD.encode(raw)}))
}
fn content(url: &str, mime: String) -> Result<Value> {
    if url.starts_with("data:") {
        let (kind, raw) = parse_data_uri(
            url,
            ParseDataUriOptions {
                fallback_mime: Some(mime),
            },
        )
        .map_err(|_| invalid("invalid audio data URI"))?;
        if !matches!(
            kind.as_str(),
            "audio/wav"
                | "audio/mp3"
                | "audio/aiff"
                | "audio/aac"
                | "audio/ogg"
                | "audio/flac"
                | "audio/mpeg"
                | "audio/m4a"
                | "audio/l16"
                | "audio/s16le"
                | "audio/opus"
                | "audio/alaw"
                | "audio/mulaw"
        ) {
            return Err(invalid("unsupported audio MIME type"));
        }
        return inline(&kind, &raw);
    }
    if !Url::parse(url).is_ok_and(|u| {
        u.scheme() == "https"
            && u.host_str() == Some("generativelanguage.googleapis.com")
            && u.username().is_empty()
            && u.password().is_none()
            && u.port().is_none()
            && u.path().starts_with("/v1beta/files/")
    }) {
        return Err(invalid(
            "expected an inline recording or a Gemini Files API URI",
        ));
    }
    Ok(json!({"type":"audio","uri":url,"mime_type":mime}))
}
fn part(audio: SttAudio) -> Result<Value> {
    let (pcm, rate, channels) = match audio {
        SttAudio::Content(c) => return content(&c.url, c.mime_type),
        SttAudio::Frame(f) if f.sample_width == 2 => (f.data, f.sample_rate, f.channels),
        SttAudio::Chunk(c) if matches!(c.format.as_str(), "pcm" | "pcm_s16le") => {
            (c.data, c.sample_rate, c.channels)
        }
        SttAudio::Chunk(_) | SttAudio::Frame(_) => return Err(invalid("expected decoded PCM16")),
    };
    if pcm.is_empty() {
        return Err(invalid("cannot transcribe empty audio"));
    }
    let wav = roomkit_providers_speech::pcm16_wav(&pcm, rate, channels)
        .map_err(|_| invalid("invalid PCM16 frame"))?;
    inline("audio/wav", &wav)
}

pub(super) async fn response(mut response: Response) -> Result<Value> {
    let status = response.status();
    if !status.is_success() {
        return Err(failed(
            "Gemini refused the recording",
            Some(status.as_u16()),
        ));
    }
    let mut buffer = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(transport)? {
        if buffer.len() + chunk.len() > 64 * 1024 * 1024 {
            return Err(failed("Gemini transcript exceeds 64 MiB", None));
        }
        buffer.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&buffer).map_err(|_| failed("invalid Gemini response", None))
}
impl GeminiSTTProvider {
    /// # Errors
    /// Rejects invalid recognition settings, insecure endpoints and missing TLS.
    pub fn new(cfg: GeminiSTTConfig) -> Result<Self> {
        cfg.check()?;
        let base = Url::parse(&cfg.base_url).map_err(|_| invalid("invalid Gemini endpoint"))?;
        roomkit_providers_http::validate_api_base_url(base.as_str())
            .map_err(|_| invalid("invalid Gemini endpoint"))?;
        if base.query().is_some() || base.fragment().is_some() {
            return Err(invalid("unexpected query or fragment on Gemini endpoint"));
        }
        let tls = roomkit_providers_http::tls_config().map_err(transport)?;
        let http = Client::builder()
            .tls_backend_preconfigured(tls)
            .connect_timeout(Duration::from_secs_f64(cfg.connect_timeout))
            .timeout(Duration::from_secs_f64(cfg.timeout))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(transport)?;
        Ok(Self { cfg, http, base })
    }
    /// Transcribe a recording with full speaker and word timing.
    ///
    /// # Errors
    /// Reports invalid input, upload failures and unusable transcription responses.
    pub async fn transcribe_recording(&self, source: Recording) -> Result<Transcript> {
        let (audio, mut uploaded) = match source {
            Recording::Path(path) => upload::prepare(self, &path).await?,
            Recording::Audio(audio) => (part(audio)?, None),
        };
        let result = self.recognize(audio).await;
        if let Some(file) = uploaded.as_mut() {
            file.delete().await;
        }
        result
    }
    async fn recognize(&self, audio: Value) -> Result<Transcript> {
        let request = self.cfg.request(&audio);
        let url = format!("{}/interactions", self.base.as_str().trim_end_matches('/'));
        let reply = self
            .http
            .post(url)
            .header(KEY_HEADER, &self.cfg.api_key)
            .header("content-type", "application/json")
            .body(request.to_string())
            .send()
            .await
            .map_err(transport)?;
        let value = response(reply).await?;
        Transcript::parse(&value, self.cfg.dedicated(), self.cfg.language.as_deref())
    }
}
impl SttProvider for GeminiSTTProvider {
    fn name(&self) -> &'static str {
        "GeminiSTT"
    }
    fn supports_streaming(&self) -> bool {
        false
    }
    fn supports_diarization(&self) -> bool {
        self.cfg.speaker_segments
    }
    fn transcribe<'a>(
        &'a self,
        audio: SttAudio,
        _language: Option<&'a str>,
    ) -> VoiceFuture<'a, TranscriptionResult> {
        Box::pin(async move {
            let transcript = self.transcribe_recording(Recording::Audio(audio)).await?;
            let mut result = TranscriptionResult::new(transcript.plain_text());
            if self.supports_diarization() {
                result.segments = transcript.speaker_segments();
            }
            if !transcript.language.is_empty() {
                result.language = Some(transcript.language);
            }
            Ok(result)
        })
    }
}

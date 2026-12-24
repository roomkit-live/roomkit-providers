//! Grok speech via HTTP for complete text and WebSocket for incremental text.
mod config;
use base64::{Engine, engine::general_purpose::STANDARD};
pub use config::{GROK_VOICES, GrokTTSConfig};
use futures_util::{StreamExt, TryStreamExt, stream};
use roomkit::{
    ChannelError,
    model::AudioContent,
    voice::{AudioChunk, TtsContext, TtsProvider, VoiceFuture},
};
use roomkit_providers_speech::{
    Audio,
    duplex::{self, Protocol, Text},
    finish_audio,
    remote::Http,
    synthesis::{checked, endpoint, failure, pcm, send},
};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::timeout;

const NAME: &str = "GrokTTS";
type Result<T> = std::result::Result<T, ChannelError>;

struct Grok;
impl Protocol for Grok {
    const LABEL: &'static str = NAME;
    fn input(&self, text: Option<String>) -> Value {
        match text {
            Some(delta) => json!({"type":"text.delta","delta":delta}),
            None => json!({"type":"text.done"}),
        }
    }
    fn output<'a>(&self, event: &'a Value) -> Result<(Option<&'a str>, bool)> {
        match event.get("type").and_then(Value::as_str) {
            Some("audio.done") => Ok((None, true)),
            Some("audio.delta") => Ok((
                Some(
                    event
                        .get("delta")
                        .and_then(Value::as_str)
                        .ok_or("missing Grok audio")?,
                ),
                false,
            )),
            Some("error") => {
                let status = event
                    .pointer("/error/status")
                    .and_then(Value::as_u64)
                    .and_then(|s| u16::try_from(s).ok());
                Err(failure(
                    NAME,
                    status,
                    status.is_some_and(|s| s == 429 || s >= 500),
                ))
            }
            _ => Ok((None, false)),
        }
    }
}

/// A synthesizer with one shared HTTP client and one WebSocket per live reply.
#[derive(Debug)]
pub struct GrokTTSProvider {
    cfg: GrokTTSConfig,
    http: Http,
}

impl GrokTTSProvider {
    /// # Errors
    /// Checks endpoints, codec, credentials and timeouts without network access.
    pub fn new(cfg: GrokTTSConfig) -> Result<Self> {
        cfg.mime()?;
        if cfg.sample_rate == 0
            || cfg.bit_rate == 0
            || cfg.language.trim().is_empty()
            || cfg.voice_id.trim().is_empty()
            || endpoint(&cfg.base_url)?.query().is_some()
        {
            return Err("invalid Grok speech configuration".into());
        }
        cfg.socket_url(None)?;
        let http =
            Http::new("Bearer", &cfg.api_key)?.with_timeouts(cfg.connect_timeout, cfg.timeout)?;
        Ok(Self { cfg, http })
    }
    async fn response(
        &self,
        text: &str,
        voice: Option<&str>,
        codec: &str,
    ) -> Result<reqwest::Response> {
        let url = format!("{}/tts", self.cfg.base_url.trim_end_matches('/'));
        let request = self
            .http
            .post(&url)
            .await?
            .json(&self.cfg.body(text, voice, codec));
        checked(send(request, NAME).await?, NAME)
    }
    async fn complete(&self, text: &str, voice: Option<&str>) -> Result<AudioContent> {
        let cfg = &self.cfg;
        let mut response = self.response(text, voice, &cfg.codec).await?;
        let mut data = Vec::new();
        while let Some(bytes) = response
            .chunk()
            .await
            .map_err(|_| failure(NAME, None, true))?
        {
            if data.len().saturating_add(bytes.len()) > 128 * 1024 * 1024 {
                return Err("Grok audio exceeds 128 MiB".into());
            }
            data.extend_from_slice(&bytes);
        }
        let mime = cfg.mime()?;
        let mut clip = AudioContent::new(format!("data:{mime};base64,{}", STANDARD.encode(&data)))?;
        clip.mime_type = mime.into();
        clip.transcript = Some(text.into());
        let size = match cfg.codec.as_str() {
            "pcm" => Some(data.len()),
            "wav" => Some(data.len().saturating_sub(44)),
            _ => None,
        };
        clip.duration_seconds = size
            .and_then(|n| u32::try_from(n / 2).ok())
            .map(|n| f64::from(n) / f64::from(cfg.sample_rate));
        Ok(clip)
    }
    async fn http_stream(&self, text: &str, voice: Option<&str>) -> Result<Audio<'static>> {
        let response = self.response(text, voice, self.cfg.stream_codec()).await?;
        let sample_rate = self.cfg.sample_rate;
        let format = self.cfg.format();
        if format == "pcm_s16le" {
            return Ok(pcm(response, sample_rate, NAME));
        }
        Ok(stream::try_unfold(response, move |mut res| async move {
            let bytes = res.chunk().await.map_err(|_| failure(NAME, None, true))?;
            Ok(bytes.map(|data| {
                (
                    AudioChunk {
                        sample_rate,
                        format: format.into(),
                        ..AudioChunk::new(data)
                    },
                    res,
                )
            }))
        })
        .boxed())
    }
    async fn live<'a>(&self, text: Text<'a>, voice: Option<&str>) -> Result<Audio<'a>> {
        let cfg = &self.cfg;
        let url = cfg.socket_url(voice)?;
        let socket = duplex::connect(
            &url,
            &cfg.api_key,
            None,
            NAME,
            Duration::try_from_secs_f64(cfg.connect_timeout)?,
        )
        .await?;
        let audio = duplex::exchange(socket, Some(text), Grok, cfg.sample_rate, cfg.format());
        let budget = Duration::try_from_secs_f64(cfg.timeout)?;
        Ok(stream::try_unfold(audio, move |mut input| async move {
            let frame = timeout(budget, input.try_next())
                .await
                .map_err(|_| failure(NAME, None, true))??;
            Ok(frame.map(|f| (f, input)))
        })
        .boxed())
    }
    fn finish<'a>(&self, input: Audio<'a>) -> Audio<'a> {
        let format = self.cfg.format();
        finish_audio(input, self.cfg.sample_rate)
            .map_ok(move |mut frame| {
                if frame.is_final {
                    frame.format = format.into();
                }
                frame
            })
            .boxed()
    }
}

impl TtsProvider for GrokTTSProvider {
    fn name(&self) -> &'static str {
        NAME
    }
    fn default_voice(&self) -> Option<&str> {
        Some(&self.cfg.voice_id)
    }
    fn supports_streaming_input(&self) -> bool {
        true
    }
    fn synthesize<'a>(
        &'a self,
        text: &'a str,
        voice: Option<&'a str>,
    ) -> VoiceFuture<'a, AudioContent> {
        Box::pin(self.complete(text, voice))
    }
    fn synthesize_stream<'a>(
        &'a self,
        text: &'a str,
        voice: Option<&'a str>,
        _: Option<&'a TtsContext>,
    ) -> Audio<'a> {
        self.finish(
            stream::once(self.http_stream(text, voice))
                .try_flatten()
                .boxed(),
        )
    }
    fn synthesize_stream_input<'a>(
        &'a self,
        text: Text<'a>,
        voice: Option<&'a str>,
        _: Option<&'a TtsContext>,
    ) -> Audio<'a> {
        self.finish(stream::once(self.live(text, voice)).try_flatten().boxed())
    }
}

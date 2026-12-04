//! ElevenLabs text-to-speech for RoomKit (RFC §12.2 and §12.2.2).
mod catalog;
mod config;
mod stitching;
mod streaming;
mod voices;
use base64::{Engine, engine::general_purpose::STANDARD};
use bytes::Bytes;
pub use config::ElevenLabsConfig;
use futures_util::{
    StreamExt, TryStreamExt,
    stream::{self, BoxStream},
};
use reqwest::header::HeaderValue;
use roomkit::{
    ChannelError,
    model::AudioContent,
    voice::{
        AudioChunk, TtsContext, TtsContextLevel, TtsProvider, VoiceFuture, VoiceInfo, filter_voices,
    },
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::OnceCell;
use url::Url;

/// Standalone ElevenLabs synthesis from complete or streaming text.
#[derive(Debug)]
pub struct ElevenLabsTtsProvider {
    config: ElevenLabsConfig,
    base: Url,
    client: tokio::sync::Mutex<Option<reqwest::Client>>,
    history: Mutex<HashMap<String, Arc<stitching::History>>>,
    voices: OnceCell<Vec<VoiceInfo>>,
}

impl ElevenLabsTtsProvider {
    /// Configure the synthesizer. No network request is made until the first call.
    ///
    /// # Errors
    /// Returns an error if the API key cannot be sent as a header.
    pub fn new(config: ElevenLabsConfig) -> Result<Self, ChannelError> {
        key_header(&config.api_key)?;
        Ok(Self {
            config,
            base: Url::parse("https://api.elevenlabs.io/v1/")?,
            client: tokio::sync::Mutex::new(None),
            history: Mutex::default(),
            voices: OnceCell::new(),
        })
    }

    /// Direct a newly configured provider at a local HTTP peer for offline examples and tests.
    ///
    /// # Errors
    /// Refuses addresses outside loopback.
    #[doc(hidden)]
    pub fn point_at(&mut self, fake: std::net::SocketAddr) -> Result<(), ChannelError> {
        if !fake.ip().is_loopback() {
            return Err("the ElevenLabs test endpoint must be loopback".into());
        }
        self.base = Url::parse(&format!("http://{fake}/v1/"))?;
        self.client.get_mut().take();
        self.voices.take();
        self.history
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        Ok(())
    }

    /// The curated catalog can be read without a credential or network access.
    pub fn available_voices() -> Vec<VoiceInfo> {
        catalog::voices()
    }

    async fn client(&self) -> Result<reqwest::Client, ChannelError> {
        let mut slot = self.client.lock().await;
        if let Some(client) = slot.as_ref() {
            return Ok(client.clone());
        }
        let tls = tokio::task::spawn_blocking(roomkit_providers_http::tls_config).await??;
        let builder = reqwest::Client::builder();
        // Only the explicit loopback test endpoint uses HTTP.
        let builder = if self.base.scheme() == "http" {
            builder.no_proxy()
        } else {
            builder
        };
        let client = builder
            .tls_backend_preconfigured(tls)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(60))
            .build()?;
        *slot = Some(client.clone());
        Ok(client)
    }

    fn voice<'a>(&'a self, voice: Option<&'a str>) -> &'a str {
        voice
            .filter(|v| !v.is_empty())
            .unwrap_or(&self.config.voice_id)
    }

    async fn request(
        &self,
        text: &str,
        voice: &str,
        stream: bool,
        context: Option<&TtsContext>,
    ) -> Result<(reqwest::Response, Option<stitching::Pending>), ChannelError> {
        if matches!(voice, "" | "." | "..") {
            return Err("ElevenLabs requires a voice ID".into());
        }
        let mut url = self.base.join("text-to-speech")?;
        {
            let mut path = url
                .path_segments_mut()
                .map_err(|()| "invalid ElevenLabs endpoint")?;
            path.push(voice);
            if stream {
                path.push("stream");
            }
        }
        url.query_pairs_mut()
            .append_pair("output_format", &self.config.output_format);
        if let Some(level) = self.config.latency() {
            url.query_pairs_mut()
                .append_pair("optimize_streaming_latency", &level.to_string());
        }
        let mut body = self.config.body(text);
        let prior = context
            .filter(|_| self.context_level() == TtsContextLevel::SelfOnly)
            .map(|context| {
                let history = Arc::clone(
                    self.history
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .entry(context.context_id.clone())
                        .or_default(),
                );
                history.apply(&mut body, context, voice);
                (history, context)
            });
        let response = self
            .client()
            .await?
            .post(url)
            .header("xi-api-key", key_header(&self.config.api_key)?)
            .json(&body)
            .send()
            .await?;
        let response = success(response)?;
        let pending = prior.and_then(|(history, c)| {
            let id = response.headers().get("request-id")?.to_str().ok()?;
            if id.is_empty() {
                return None;
            }
            Some(stitching::Pending {
                history,
                turn: c.next_turn_id.clone(),
                voice: voice.to_owned(),
                request: id.to_owned(),
            })
        });
        Ok((response, pending))
    }

    fn chunk(&self, data: Bytes, is_final: bool) -> AudioChunk {
        let (_, format, rate) = self.config.format();
        let mut audio = AudioChunk::new(data);
        audio.format = format.into();
        audio.sample_rate = rate;
        audio.is_final = is_final;
        audio
    }
}

fn success(response: reqwest::Response) -> Result<reqwest::Response, ChannelError> {
    let response = response.error_for_status()?;
    if !response.status().is_success() {
        return Err(format!("unexpected ElevenLabs HTTP status {}", response.status()).into());
    }
    Ok(response)
}

fn key_header(key: &str) -> Result<HeaderValue, ChannelError> {
    if key.is_empty() {
        return Err("missing ElevenLabs API key".into());
    }
    let mut header = HeaderValue::from_str(key).map_err(|_| "invalid ElevenLabs API key")?;
    header.set_sensitive(true);
    Ok(header)
}

impl TtsProvider for ElevenLabsTtsProvider {
    fn name(&self) -> &'static str {
        "ElevenLabsTTS"
    }
    fn default_voice(&self) -> Option<&str> {
        Some(&self.config.voice_id)
    }
    fn context_level(&self) -> TtsContextLevel {
        if self.config.use_context && !self.config.model().contains("v3") {
            TtsContextLevel::SelfOnly
        } else {
            TtsContextLevel::None
        }
    }
    fn close(&self) -> VoiceFuture<'_> {
        Box::pin(async {
            self.client.lock().await.take();
            Ok(())
        })
    }
    fn release_context(&self, context_id: &str) {
        self.history
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(context_id);
    }
    fn available_voices() -> Vec<VoiceInfo> {
        Self::available_voices()
    }
    fn list_voices<'a>(
        &'a self,
        language: Option<&'a str>,
        gender: Option<&'a str>,
        query: Option<&'a str>,
    ) -> VoiceFuture<'a, Vec<VoiceInfo>> {
        Box::pin(async move {
            let all = self.voices.get_or_try_init(|| voices::fetch(self)).await?;
            Ok(filter_voices(all.clone(), language, gender, query))
        })
    }
    fn synthesize<'a>(
        &'a self,
        text: &'a str,
        voice: Option<&'a str>,
    ) -> VoiceFuture<'a, AudioContent> {
        Box::pin(async move {
            let (response, _) = self.request(text, self.voice(voice), false, None).await?;
            let (mime, _, _) = self.config.format();
            let bytes = response.bytes().await?;
            let mut audio =
                AudioContent::new(format!("data:{mime};base64,{}", STANDARD.encode(bytes)))?;
            audio.mime_type = mime.into();
            audio.transcript = Some(text.into());
            #[expect(
                clippy::cast_precision_loss,
                reason = "duration is a floating-point estimate at 150 words per minute"
            )]
            let seconds = text.split_whitespace().count() as f64 * 0.4;
            audio.duration_seconds = Some(seconds);
            Ok(audio)
        })
    }
    fn supports_streaming_input(&self) -> bool {
        self.config.stream_input && streaming::Wire::for_model(self.config.model()).is_some()
    }

    fn synthesize_stream_input<'a>(
        &'a self,
        text: BoxStream<'a, Result<String, ChannelError>>,
        voice: Option<&'a str>,
        _context: Option<&'a TtsContext>,
    ) -> BoxStream<'a, Result<AudioChunk, ChannelError>> {
        streaming::synthesize(self, text, self.voice(voice))
    }

    fn synthesize_stream<'a>(
        &'a self,
        text: &'a str,
        voice: Option<&'a str>,
        context: Option<&'a TtsContext>,
    ) -> BoxStream<'a, Result<AudioChunk, ChannelError>> {
        stream::once(async move {
            let response = self.request(text, self.voice(voice), true, context).await?;
            Ok::<_, ChannelError>(stream::try_unfold(
                Some(response),
                move |state| async move {
                    let Some((mut response, pending)) = state else {
                        return Ok::<_, ChannelError>(None);
                    };
                    while let Some(bytes) = response.chunk().await? {
                        if !bytes.is_empty() {
                            return Ok(Some((self.chunk(bytes, false), Some((response, pending)))));
                        }
                    }
                    if let Some(p) = pending {
                        p.finish();
                    }
                    Ok(Some((self.chunk(Bytes::new(), true), None)))
                },
            ))
        })
        .try_flatten()
        .boxed()
    }
}

#[cfg(test)]
mod tests;

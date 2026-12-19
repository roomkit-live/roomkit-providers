//! Streaming speech from a separately running ZONOS3 v2 HTTP server.
mod config;
mod pcm;
mod voices;

pub use config::{SpeakerMode, ZonosTtsConfig};
use futures_util::{
    StreamExt, TryStreamExt,
    stream::{self, BoxStream},
};
use reqwest::{Client, RequestBuilder, Response, Url};
use roomkit::{
    ChannelError,
    model::AudioContent,
    voice::{TtsContext, TtsProvider, VoiceFuture, VoiceInfo, filter_voices},
};
use roomkit_providers_client::endpoint::joined;
use roomkit_providers_speech::{Audio, collect_wav_bounded, finish_audio, has_speech, phrases};
use serde::Serialize;
use std::{fmt, time::Duration};

/// ZONOS3 Mini streams mono 44.1 kHz audio.
pub const SAMPLE_RATE: u32 = 44_100;
const MAX_BUFFERED_PCM_BYTES: usize = 32 * 1024 * 1024;

#[derive(Serialize)]
struct Generate<'a> {
    text: &'a str,
    language: &'a str,
    format: &'static str,
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    speaker_embedding_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    speaker_mode: Option<SpeakerMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    condition_buckets: Option<Buckets>,
    #[serde(skip_serializing_if = "Option::is_none")]
    silence_prefill_frames: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    seed: Option<u32>,
}

#[derive(Serialize)]
struct Buckets {
    speaking_rate: u8,
}

/// A reusable HTTP connection pool and per-utterance synthesis defaults.
#[derive(Clone)]
pub struct ZonosTtsProvider {
    client: Client,
    api: Url,
    config: ZonosTtsConfig,
}

impl fmt::Debug for ZonosTtsProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ZonosTtsProvider")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl ZonosTtsProvider {
    /// Configure the client without loading weights or contacting the server.
    ///
    /// # Errors
    /// Invalid URL, credentials, synthesis settings or HTTP client configuration.
    pub fn new(mut config: ZonosTtsConfig) -> Result<Self, ChannelError> {
        let base = roomkit_providers_http::validate_api_base_url(&config.base_url)
            .map_err(|_| "ZONOS3 requires HTTPS or loopback HTTP without credentials in the URL")?;
        let api = joined(base, "/v2/").map_err(|_| "invalid ZONOS3 server URL")?;
        let mut builder = Client::builder()
            .tls_backend_preconfigured(roomkit_providers_http::tls_config()?)
            .default_headers(config.prepare()?)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(120));
        if api.scheme() == "http" {
            builder = builder.no_proxy();
        }
        Ok(Self {
            client: builder.build()?,
            api,
            config,
        })
    }

    async fn request(
        &self,
        text: String,
        voice: Option<&str>,
    ) -> Result<Audio<'static>, ChannelError> {
        let config = &self.config;
        let body = Generate {
            text: &text,
            language: &config.language,
            format: "pcm",
            stream: true,
            speaker_embedding_id: voice.or(self.default_voice()),
            speaker_mode: config.speaker_mode,
            condition_buckets: config
                .speaking_rate_bucket
                .map(|speaking_rate| Buckets { speaking_rate }),
            silence_prefill_frames: config.silence_prefill_frames,
            seed: config.seed,
        };
        let response = send(self.client.post(self.api.join("generate")?).json(&body)).await?;
        pcm::audio(response)
    }

    fn render<'a>(
        &'a self,
        text: BoxStream<'a, Result<String, ChannelError>>,
        voice: Option<&'a str>,
    ) -> Audio<'a> {
        let frames = text
            .and_then(move |text| self.request(text, voice))
            .try_flatten()
            .boxed();
        finish_audio(frames, SAMPLE_RATE)
    }
}

async fn send(request: RequestBuilder) -> Result<Response, ChannelError> {
    let response = request.send().await.map_err(reqwest::Error::without_url)?;
    if !response.status().is_success() {
        return Err(format!("ZONOS3 returned HTTP {}", response.status()).into());
    }
    Ok(response)
}

impl TtsProvider for ZonosTtsProvider {
    fn name(&self) -> &'static str {
        "ZonosTTS"
    }

    fn default_voice(&self) -> Option<&str> {
        self.config.voice.as_deref()
    }

    fn supports_sentence_synthesis(&self) -> bool {
        true
    }

    fn warmup(&self) -> VoiceFuture<'_> {
        Box::pin(async move {
            send(self.client.get(self.api.join("health")?)).await?;
            Ok(())
        })
    }

    fn list_voices<'a>(
        &'a self,
        language: Option<&'a str>,
        gender: Option<&'a str>,
        query: Option<&'a str>,
    ) -> VoiceFuture<'a, Vec<VoiceInfo>> {
        Box::pin(async move {
            let mut response = send(self.client.get(self.api.join("speakers")?)).await?;
            let mut data = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(reqwest::Error::without_url)?
            {
                if data.len() + chunk.len() > 4 * 1024 * 1024 {
                    return Err("ZONOS3 speaker catalog exceeds 4 MiB".into());
                }
                data.extend_from_slice(&chunk);
            }
            let catalog: voices::Catalog =
                serde_json::from_slice(&data).map_err(|_| "invalid ZONOS3 speaker catalog")?;
            let voices = catalog.speakers.into_iter().map(VoiceInfo::from).collect();
            Ok(filter_voices(voices, language, gender, query))
        })
    }

    fn synthesize<'a>(
        &'a self,
        text: &'a str,
        voice: Option<&'a str>,
    ) -> VoiceFuture<'a, AudioContent> {
        Box::pin(collect_wav_bounded(
            self.synthesize_stream(text, voice, None),
            text,
            MAX_BUFFERED_PCM_BYTES,
        ))
    }

    fn synthesize_stream<'a>(
        &'a self,
        text: &'a str,
        voice: Option<&'a str>,
        _: Option<&'a TtsContext>,
    ) -> Audio<'a> {
        let phrase = has_speech(text).then(|| Ok(text.to_owned()));
        self.render(stream::iter(phrase).boxed(), voice)
    }

    fn synthesize_stream_input<'a>(
        &'a self,
        text: BoxStream<'a, Result<String, ChannelError>>,
        voice: Option<&'a str>,
        _: Option<&'a TtsContext>,
    ) -> Audio<'a> {
        self.render(phrases(text), voice)
    }
}

#[cfg(test)]
mod tests;

//! Deepgram speech recognition and Voice Agent for RoomKit.
pub mod agent;
pub use agent::{DeepgramAgentConfig, DeepgramAgentProvider};
mod audio;
mod config;
mod flux;
mod streaming;
mod timing;
mod transcript;
pub use audio::DeepgramInputError;
pub use config::{DeepgramConfig, Endpointing};

use futures_util::stream::BoxStream;
use roomkit::{
    ChannelError,
    voice::{AudioChunk, SttAudio, SttProvider, TranscriptionResult, VoiceFuture},
};
use serde_json::{Value, json};
use std::time::Duration;
use url::Url;

/// The Deepgram batch and streaming recognizer.
#[derive(Debug)]
pub struct DeepgramSttProvider {
    config: DeepgramConfig,
    streaming_url: Url,
    batch_url: Url,
    http: tokio::sync::OnceCell<reqwest::Client>,
}

impl DeepgramSttProvider {
    /// Configure the recognizer. Its network connections open when audio arrives.
    ///
    /// # Errors
    /// Returns an error for conflicting diarization settings or invalid Flux options.
    pub fn new(config: DeepgramConfig) -> Result<Self, ChannelError> {
        if config.diarize && config.diarize_model.is_some() {
            return Err("diarize and diarize_model are exclusive".into());
        }
        let streaming_url = if config.is_flux() {
            flux::validate(&config)?;
            "wss://api.deepgram.com/v2/listen"
        } else {
            if config.eot_threshold.is_some() || config.eot_timeout_ms.is_some() {
                return Err(
                    "eot_threshold and eot_timeout_ms require a Deepgram Flux model".into(),
                );
            }
            "wss://api.deepgram.com/v1/listen"
        };
        Ok(Self {
            config,
            http: tokio::sync::OnceCell::new(),
            streaming_url: Url::parse(streaming_url)?,
            batch_url: Url::parse("https://api.deepgram.com/v1/listen")?,
        })
    }

    /// Direct only the live recognizer at a local peer for offline integration tests.
    ///
    /// # Errors
    /// Refuses addresses outside loopback.
    #[doc(hidden)]
    pub fn point_stream_at(&mut self, peer: std::net::SocketAddr) -> Result<(), ChannelError> {
        if !peer.ip().is_loopback() {
            return Err("the Deepgram test endpoint must be loopback".into());
        }
        self.streaming_url = Url::parse(&format!("ws://{peer}{}", self.streaming_url.path()))?;
        Ok(())
    }

    /// Direct both recognition modes at the same offline test peer.
    ///
    /// # Errors
    /// Refuses addresses outside loopback.
    #[doc(hidden)]
    pub fn point_at(&mut self, peer: std::net::SocketAddr) -> Result<(), ChannelError> {
        self.point_stream_at(peer)?;
        self.batch_url = Url::parse(&format!("http://{peer}{}", self.batch_url.path()))?;
        Ok(())
    }

    async fn recognize(
        &self,
        audio: SttAudio,
        language: Option<&str>,
    ) -> Result<TranscriptionResult, ChannelError> {
        if self.config.is_flux() {
            return Err(DeepgramInputError("Deepgram Flux requires transcribe_stream").into());
        }
        let mut url = self.config.url(&self.batch_url, language);
        // A batch exposes one transcript. Ask the service to mix all input channels into it.
        url.query_pairs_mut().append_pair("multichannel", "false");
        if self.config.filler_words {
            url.query_pairs_mut().append_pair("filler_words", "true");
        }
        if self.config.profanity_filter {
            url.query_pairs_mut()
                .append_pair("profanity_filter", "true");
        }
        let client = self.http.get_or_try_init(http_client).await?;
        let mut auth =
            reqwest::header::HeaderValue::from_str(&format!("Token {}", self.config.api_key))
                .map_err(|_| "invalid Deepgram API key")?;
        auth.set_sensitive(true);
        let request = match audio {
            SttAudio::Content(content) => client.post(url).json(&json!({"url": content.url})),
            SttAudio::Chunk(chunk) => {
                let pcm = audio::Pcm::chunk(&chunk)?;
                pcm_request(client, url, chunk.data, pcm)
            }
            SttAudio::Frame(frame) => {
                let pcm = audio::Pcm::frame(&frame)?;
                pcm_request(client, url, frame.data, pcm)
            }
        };
        let response = request
            .header(reqwest::header::AUTHORIZATION, auth)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(reqwest::Error::without_url)?;
        let message: Value = response.json().await.map_err(reqwest::Error::without_url)?;
        let channel = message
            .pointer("/results/channels/0")
            .unwrap_or(&Value::Null);
        Ok(
            transcript::read(channel, true, true, self.supports_diarization())
                .unwrap_or_else(|| TranscriptionResult::new("")),
        )
    }
}

impl SttProvider for DeepgramSttProvider {
    fn name(&self) -> &'static str {
        "DeepgramSTT"
    }
    fn supports_streaming(&self) -> bool {
        true
    }
    fn supports_speech_end(&self) -> bool {
        self.config.is_flux()
            || !matches!(
                self.config.endpointing,
                Endpointing::Enabled(false) | Endpointing::Milliseconds(0)
            )
            || self.config.utterance_end_ms.is_some_and(|ms| ms > 0)
    }
    fn keeps_stream_across_turns(&self) -> bool {
        true
    }
    fn supports_language_override(&self) -> bool {
        self.config.flux_family() != "flux-general-en"
    }
    fn supports_diarization(&self) -> bool {
        self.config.diarize_model.is_some()
    }

    fn transcribe<'a>(
        &'a self,
        audio: SttAudio,
        language: Option<&'a str>,
    ) -> VoiceFuture<'a, TranscriptionResult> {
        Box::pin(self.recognize(audio, language))
    }

    fn transcribe_stream<'a>(
        &'a self,
        audio_stream: BoxStream<'a, Result<AudioChunk, ChannelError>>,
        language: Option<&'a str>,
    ) -> BoxStream<'a, Result<TranscriptionResult, ChannelError>> {
        streaming::recognize(self, audio_stream, language)
    }
}

fn pcm_request(
    client: &reqwest::Client,
    mut url: Url,
    data: bytes::Bytes,
    pcm: audio::Pcm,
) -> reqwest::RequestBuilder {
    url.query_pairs_mut()
        .append_pair("sample_rate", &pcm.rate.to_string())
        .append_pair("channels", &pcm.channels.to_string())
        .append_pair("encoding", "linear16");
    client
        .post(url)
        .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
        .body(data)
}

#[cfg(test)]
mod flux_tests;
#[cfg(test)]
mod tests;

async fn http_client() -> Result<reqwest::Client, ChannelError> {
    let tls = tokio::task::spawn_blocking(roomkit_providers_http::tls_config).await??;
    Ok(reqwest::Client::builder()
        .tls_backend_preconfigured(tls)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(60))
        .build()?)
}

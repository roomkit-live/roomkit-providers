//! Deepgram speech recognition on RoomKit's STT interface (RFC §12.2).
mod config;
mod streaming;
mod transcript;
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
    /// A legacy diarization flag and a diarization model are mutually exclusive.
    pub fn new(config: DeepgramConfig) -> Result<Self, ChannelError> {
        if config.diarize && config.diarize_model.is_some() {
            return Err("diarize and diarize_model are exclusive".into());
        }
        Ok(Self {
            config,
            http: tokio::sync::OnceCell::new(),
            streaming_url: Url::parse("wss://api.deepgram.com/v1/listen")?,
            batch_url: Url::parse("https://api.deepgram.com/v1/listen")?,
        })
    }

    async fn recognize(
        &self,
        audio: SttAudio,
        language: Option<&str>,
    ) -> Result<TranscriptionResult, ChannelError> {
        let url = self.config.url(&self.batch_url, language);
        let client = self.http.get_or_try_init(http_client).await?;
        let mut auth =
            reqwest::header::HeaderValue::from_str(&format!("Token {}", self.config.api_key))
                .map_err(|_| "invalid Deepgram API key")?;
        auth.set_sensitive(true);
        let request = match audio {
            SttAudio::Content(content) => client.post(url).json(&json!({"url": content.url})),
            SttAudio::Chunk(chunk) => {
                pcm_request(client, url, chunk.data, chunk.sample_rate, chunk.channels)
            }
            SttAudio::Frame(frame) => {
                pcm_request(client, url, frame.data, frame.sample_rate, frame.channels)
            }
        };
        let response = request
            .header(reqwest::header::AUTHORIZATION, auth)
            .send()
            .await?
            .error_for_status()?;
        let message: Value = response.json().await?;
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
    fn supports_language_override(&self) -> bool {
        true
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
    rate: u32,
    channels: u16,
) -> reqwest::RequestBuilder {
    url.query_pairs_mut()
        .append_pair("sample_rate", &rate.to_string())
        .append_pair("channels", &channels.to_string())
        .append_pair("encoding", "linear16")
        .append_pair("multichannel", if channels > 1 { "true" } else { "false" });
    client
        .post(url)
        .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
        .body(data)
}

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

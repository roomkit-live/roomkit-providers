//! Speech from a separately running llama-server.
mod pcm;
#[cfg(test)]
mod tests;

use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{
    StreamExt, TryStreamExt,
    stream::{self, BoxStream},
};
use reqwest::{Client, Url};
use roomkit::{
    ChannelError,
    model::AudioContent,
    voice::{TtsContext, TtsProvider, VoiceFuture},
};
use roomkit_providers_speech::{Audio, collect_wav_bounded, finish_audio, has_speech, phrases};
use std::time::Duration;

const MAX_BUFFERED_PCM_BYTES: usize = 32 * 1024 * 1024;

/// An HTTP client for a llama.cpp server's speech model.
pub struct LlamaCppTtsProvider {
    endpoint: Url,
    model: String,
    client: Client,
    reference: Option<SpeakerReference>,
}

impl std::fmt::Debug for LlamaCppTtsProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LlamaCppTtsProvider")
            .field(
                "endpoint",
                &roomkit_providers_client::endpoint::shown_url(self.endpoint.as_str()),
            )
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}

#[derive(serde::Serialize)]
struct SpeakerReference {
    speaker_ref_b64: String,
    speaker_ref_text: String,
}

#[derive(serde::Serialize)]
struct SpeechRequest<'a> {
    model: &'a str,
    input: &'a str,
    response_format: &'static str,
    stream_format: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    voice: Option<&'a str>,
    #[serde(flatten)]
    reference: Option<&'a SpeakerReference>,
}

impl LlamaCppTtsProvider {
    /// Connect to a configured API base such as `http://localhost:8081/v1`.
    /// Model loading and the server's lifetime belong to its operator.
    ///
    /// # Errors
    /// The base URL or model is invalid, or the HTTP client could not be configured.
    pub fn new(base_url: &str, model: &str) -> Result<Self, ChannelError> {
        let endpoint = roomkit_providers_client::endpoint::joined(base_url, "/audio/speech")
            .map_err(|_| "invalid llama.cpp API base URL")?;
        if !endpoint.username().is_empty() || endpoint.password().is_some() {
            return Err("the llama.cpp speech URL must not contain credentials".into());
        }
        if model.trim().is_empty() {
            return Err("a llama.cpp speech model is required".into());
        }
        let mut builder = Client::builder()
            .tls_backend_preconfigured(roomkit_providers_http::tls_config()?)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(120));
        if endpoint.scheme() == "http" {
            // A user-selected plaintext endpoint is contacted directly and carries no credentials.
            builder = builder.no_proxy();
        }
        Ok(Self {
            endpoint,
            model: model.to_owned(),
            client: builder.build()?,
            reference: None,
        })
    }

    /// Condition every utterance and streamed phrase on the same WAV and its exact transcript.
    /// The speech server needs a projector with a speaker encoder.
    ///
    /// # Errors
    /// Returns an error for an empty transcript, invalid WAV header or reference over 12 MiB.
    pub fn with_speaker_reference(
        mut self,
        wav: &[u8],
        transcript: &str,
    ) -> Result<Self, ChannelError> {
        if wav.len() <= 12
            || wav.len() > 12 * 1024 * 1024
            || !wav.starts_with(b"RIFF")
            || wav.get(8..12) != Some(b"WAVE")
        {
            return Err("expected a speaker reference WAV up to 12 MiB".into());
        }
        if transcript.trim().is_empty() {
            return Err("the speaker reference needs its transcript".into());
        }
        self.reference = Some(SpeakerReference {
            speaker_ref_b64: STANDARD.encode(wav),
            speaker_ref_text: transcript.trim().to_owned(),
        });
        Ok(self)
    }

    async fn request(
        &self,
        text: String,
        voice: Option<&str>,
    ) -> Result<Audio<'static>, ChannelError> {
        let voice = voice.filter(|s| !s.is_empty());
        if voice.is_some() && self.reference.is_some() {
            return Err("select either a named voice or a speaker reference for llama.cpp".into());
        }
        let body = SpeechRequest {
            model: &self.model,
            input: &text,
            voice,
            reference: self.reference.as_ref(),
            response_format: "pcm",
            stream_format: "audio",
        };
        let response = self
            .client
            .post(self.endpoint.clone())
            .json(&body)
            .send()
            .await
            .map_err(reqwest::Error::without_url)?;
        if !response.status().is_success() {
            return Err(format!("llama.cpp speech returned HTTP {}", response.status()).into());
        }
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
        finish_audio(frames, 16_000)
    }
}

impl TtsProvider for LlamaCppTtsProvider {
    fn name(&self) -> &'static str {
        "LlamaCppTTS"
    }

    fn supports_streaming_input(&self) -> bool {
        true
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

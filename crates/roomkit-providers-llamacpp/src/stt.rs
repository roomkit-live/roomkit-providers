//! Recognition through llama.cpp's realtime transcription protocol.
mod session;
use futures_util::{
    StreamExt, TryStreamExt,
    stream::{self, BoxStream},
};
use roomkit::{
    ChannelError,
    voice::{AudioChunk, SttAudio, SttProvider, TranscriptionResult, VoiceFuture},
};
use std::fmt;

type Audio<'a> = BoxStream<'a, Result<AudioChunk, ChannelError>>;
type Words<'a> = BoxStream<'a, Result<TranscriptionResult, ChannelError>>;

/// A streaming PCM16 recognizer. The caller closes each utterance (typically via local VAD).
pub struct LlamaCppSttProvider {
    endpoint: reqwest::Url,
    model: String,
}

impl fmt::Debug for LlamaCppSttProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LlamaCppSttProvider")
            .finish_non_exhaustive()
    }
}

impl LlamaCppSttProvider {
    /// Select a served ASR model and an HTTP API base including `/v1`.
    ///
    /// # Errors
    /// Rejects invalid URLs, embedded credentials and empty model names.
    pub fn new(base_url: &str, model: &str) -> Result<Self, ChannelError> {
        let mut endpoint = roomkit_providers_client::endpoint::joined(base_url, "/realtime")
            .map_err(|_| "invalid llama.cpp STT base URL")?;
        if roomkit_providers_client::endpoint::has_user_information(&endpoint)
            || model.trim().is_empty()
        {
            return Err(
                "llama.cpp STT requires a model and an endpoint without embedded credentials"
                    .into(),
            );
        }
        let scheme = if endpoint.scheme() == "https" {
            "wss"
        } else {
            "ws"
        };
        endpoint
            .set_scheme(scheme)
            .map_err(|()| "invalid STT WebSocket URL")?;
        endpoint
            .query_pairs_mut()
            .append_pair("intent", "transcription")
            .append_pair("model", model);
        Ok(Self {
            endpoint,
            model: model.to_owned(),
        })
    }
}

impl SttProvider for LlamaCppSttProvider {
    fn name(&self) -> &'static str {
        "LlamaCppSTT"
    }
    fn supports_streaming(&self) -> bool {
        true
    }

    fn transcribe_stream<'a>(&'a self, audio: Audio<'a>, language: Option<&'a str>) -> Words<'a> {
        stream::once(session::open(&self.endpoint, &self.model, audio, language))
            .try_flatten()
            .boxed()
    }

    fn transcribe<'a>(
        &'a self,
        audio: SttAudio,
        language: Option<&'a str>,
    ) -> VoiceFuture<'a, TranscriptionResult> {
        Box::pin(async move {
            let chunk = match audio {
                SttAudio::Chunk(c) => c,
                SttAudio::Frame(f) if f.sample_width == 2 => {
                    let mut c = AudioChunk::new(f.data);
                    c.sample_rate = f.sample_rate;
                    c.channels = f.channels;
                    c
                }
                SttAudio::Content(_) | SttAudio::Frame(_) => {
                    return Err("llama.cpp STT requires decoded mono PCM16".into());
                }
            };
            let mut words = self.transcribe_stream(stream::iter([Ok(chunk)]).boxed(), language);
            while let Some(result) = words.try_next().await? {
                if result.is_final {
                    return Ok(result);
                }
            }
            Ok(TranscriptionResult::new(""))
        })
    }
}

#[cfg(test)]
mod tests;

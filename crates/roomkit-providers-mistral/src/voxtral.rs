//! Speech endpoints are independent of Mistral chat completions.
#![expect(
    clippy::indexing_slicing,
    reason = "serde_json reads missing keys as null and writes target locally constructed objects"
)]
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{StreamExt, TryStreamExt, stream};

use roomkit::{
    ChannelError,
    model::AudioContent,
    voice::{
        AudioChunk, SttAudio, SttProvider, TranscriptionResult, TtsContext, TtsProvider,
        VoiceFuture,
    },
};

use roomkit_providers_speech::{
    Audio, collect_wav_bounded, finish_audio,
    remote::{Http, Results},
};
use serde_json::{Value, json};

type Result<T> = std::result::Result<T, ChannelError>;
const API: &str = "https://api.mistral.ai/v1/audio";
mod audio;
mod config;
mod failure;
mod live;
mod recognition;
mod transcript;
mod turns;

pub use config::{VoxtralSTTConfig, VoxtralTurnDetection};
pub use failure::VoxtralSTTError;
pub use recognition::VoxtralSTTProvider;

/// Speech generation settings.
#[derive(Clone)]
pub struct VoxtralTTSConfig {
    key: String,
    /// Speech generation model.
    pub model: String,
    /// Voice ID or preset.
    pub voice: String,
    /// Optional expressiveness multiplier.
    pub expressiveness: Option<f32>,
}
impl VoxtralTTSConfig {
    /// Select the Mini TTS 3 alias and the standard voice.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            key: api_key.into(),
            model: "voxtral-mini-tts-3".into(),
            voice: "voice_478".into(),
            expressiveness: None,
        }
    }
}
impl std::fmt::Debug for VoxtralTTSConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoxtralTTSConfig")
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}
/// Voxtral streamed PCM16 and complete WAV synthesis.
#[derive(Debug)]
pub struct VoxtralTTSProvider {
    config: VoxtralTTSConfig,
    http: Http,
    rest: String,
}
impl VoxtralTTSProvider {
    /// # Errors
    /// Rejects missing credentials, model or voice and invalid expressiveness.
    pub fn new(config: VoxtralTTSConfig) -> Result<Self> {
        if config.model.trim().is_empty()
            || config.voice.trim().is_empty()
            || config
                .expressiveness
                .is_some_and(|n| !n.is_finite() || n < 1.0)
        {
            return Err("invalid Voxtral speech settings".into());
        }
        Ok(Self {
            http: Http::new("Bearer", &config.key)?,
            config,
            rest: format!("{API}/speech"),
        })
    }
}
impl TtsProvider for VoxtralTTSProvider {
    fn name(&self) -> &'static str {
        "VoxtralTTS"
    }
    fn default_voice(&self) -> Option<&str> {
        Some(&self.config.voice)
    }
    fn synthesize<'a>(
        &'a self,
        text: &'a str,
        voice: Option<&'a str>,
    ) -> VoiceFuture<'a, AudioContent> {
        Box::pin(collect_wav_bounded(
            self.synthesize_stream(text, voice, None),
            text,
            128 * 1024 * 1024,
        ))
    }
    fn synthesize_stream<'a>(
        &'a self,
        text: &'a str,
        voice: Option<&'a str>,
        _context: Option<&'a TtsContext>,
    ) -> Audio<'a> {
        let audio = stream::once(async move {
            let mut body = json!({
                "model": self.config.model,
                "input": text,
                "voice_id": voice.unwrap_or(&self.config.voice),
                "response_format": "pcm",
                "stream": true,
            });
            if let Some(n) = self.config.expressiveness {
                body["expressiveness"] = json!(n);
            }
            let response = self
                .http
                .post(&self.rest)
                .await?
                .json(&body)
                .send()
                .await?
                .error_for_status()?;
            let render = Render {
                response,
                buffer: vec![],
                carry: vec![],
            };
            Ok::<_, ChannelError>(stream::try_unfold(render, Render::next))
        })
        .try_flatten()
        .boxed();
        finish_audio(audio, 24000)
    }
}
struct Render {
    response: reqwest::Response,
    buffer: Vec<u8>,
    carry: Vec<u8>,
}
impl Render {
    async fn next(mut self) -> Result<Option<(AudioChunk, Self)>> {
        loop {
            if self.buffer.len() > 8 * 1024 * 1024 {
                return Err("oversized Voxtral speech event".into());
            }
            let Some(i) = self.buffer.iter().position(|b| *b == b'\n') else {
                let part = self
                    .response
                    .chunk()
                    .await?
                    .ok_or("truncated Voxtral speech stream")?;
                self.buffer.extend_from_slice(&part);
                continue;
            };
            let line: Vec<_> = self.buffer.drain(..=i).collect();
            let Some(data) = line.strip_prefix(b"data:") else {
                continue;
            };
            let event: Value = serde_json::from_slice(data)?;
            if event["type"] == "error" || event["object"] == "error" {
                return Err("Voxtral synthesis failed".into());
            }
            if event["type"] == "speech.audio.done" {
                if !self.carry.is_empty() {
                    return Err("partial Voxtral sample".into());
                }
                return Ok(None);
            }
            if event["type"] != "speech.audio.delta" {
                continue;
            }
            self.carry.extend(
                STANDARD.decode(
                    event["audio_data"]
                        .as_str()
                        .ok_or("missing Voxtral audio")?,
                )?,
            );
            let mut pcm = Vec::new();
            let complete = self.carry.len() / 4 * 4;
            for bytes in self.carry.as_chunks::<4>().0 {
                let sample = f32::from_le_bytes(*bytes);
                if !sample.is_finite() {
                    return Err("invalid float sample".into());
                }
                #[expect(clippy::cast_possible_truncation, reason = "clipped signed PCM16")]
                let scaled = (sample.clamp(-1.0, 1.0) * 32767.0) as i16;
                pcm.extend(scaled.to_le_bytes());
            }
            self.carry.drain(..complete);
            if !pcm.is_empty() {
                let chunk = AudioChunk {
                    sample_rate: 24000,
                    ..AudioChunk::new(pcm.into())
                };
                return Ok(Some((chunk, self)));
            }
        }
    }
}

#[cfg(test)]
mod tests;

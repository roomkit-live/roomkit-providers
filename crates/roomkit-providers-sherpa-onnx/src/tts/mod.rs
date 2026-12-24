//! Local speech engines driving RoomKit's incremental text and PCM streams.
mod config;
mod french;
#[cfg(feature = "linked")]
mod kokoro;
mod passages;
pub use config::SherpaOnnxTtsConfig;
pub use french::spoken_numbers;
use futures_util::{
    StreamExt, TryStreamExt,
    stream::{self, BoxStream},
};
#[cfg(feature = "linked")]
pub use kokoro::KokoroFrench;
#[cfg(not(feature = "linked"))]
type KokoroFrench = SherpaOnnxTtsConfig;
use crate::ffi::tts::{Api, Engine};
use roomkit::{
    ChannelError,
    model::AudioContent,
    voice::{AudioChunk, TtsContext, TtsProvider, VoiceFuture},
};
use roomkit_providers_speech::{collect_wav, finish_audio, has_speech, phrases};
#[cfg(not(feature = "linked"))]
mod installed;
#[cfg(not(feature = "linked"))]
pub use installed::{GenerationConfig, OfflineTtsModelConfig, OfflineTtsPocketModelConfig};
#[cfg(feature = "linked")]
pub use sherpa_onnx::{GenerationConfig, OfflineTtsModelConfig, OfflineTtsPocketModelConfig};
use std::{fmt, path::Path, sync::Arc};
use tokio::sync::{Mutex, mpsc};

/// Model files, voice selection and native per-utterance inputs.
pub trait SpeechModel: Send + Sync + 'static {
    /// Provider label for diagnostics.
    fn name(&self) -> &'static str;
    /// Divide long inputs for models that need bounded offline requests.
    fn passages(&self, text: &str) -> Vec<String> {
        vec![text.to_owned()]
    }
    /// Default voice name or speaker index.
    fn default_voice(&self) -> String;
    /// Sampling rate of an empty utterance before the model has loaded.
    fn sample_rate(&self) -> u32 {
        24_000
    }
    /// Check the requested voice, including for a silent utterance.
    /// # Errors
    /// The configured export does not recognize the name or speaker index.
    fn validate_voice(&self, voice: &str) -> Result<(), ChannelError>;
    /// Resolve native files before calling the inference library.
    /// # Errors
    /// A required file is missing or has an unsupported path.
    fn native(&self) -> Result<OfflineTtsModelConfig, ChannelError>;
    /// Resolve the selected voice and prepare one phrase.
    /// # Errors
    /// The voice or input is unsupported.
    fn request(
        &self,
        text: String,
        voice: &str,
        speakers: i32,
    ) -> Result<(String, GenerationConfig), ChannelError>;
}

/// Check a local native asset and convert its path to the UTF-8 required by sherpa.
///
/// # Errors
/// The file is missing or its name cannot cross the native boundary.
pub fn file(path: &Path) -> Result<String, ChannelError> {
    if !path.is_file() {
        return Err(format!("missing TTS file {}", path.display()).into());
    }
    path.to_str()
        .filter(|s| !s.contains('\0'))
        .map(ToOwned::to_owned)
        .ok_or_else(|| "TTS paths must be UTF-8 without NUL".into())
}

/// A local model retained across utterances. Dropping a stream cancels its native callback.
pub struct SherpaOnnxTtsProvider<M = KokoroFrench> {
    model: Arc<M>,
    voice: String,
    api: Arc<Api>,
    engine: Arc<Mutex<Option<Engine>>>,
}
impl<M: SpeechModel> fmt::Debug for SherpaOnnxTtsProvider<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct(self.model.name())
            .field("voice", &self.voice)
            .finish_non_exhaustive()
    }
}
type Audio<'a> = BoxStream<'a, Result<AudioChunk, ChannelError>>;
impl<M: SpeechModel> SherpaOnnxTtsProvider<M> {
    /// Configure a model. The first synthesis or warmup loads the weights.
    #[cfg(feature = "linked")]
    pub fn new(model: M) -> Self {
        Self::build(model, Api::linked())
    }

    /// Load the pinned C library from a trusted installation, separately from model files.
    ///
    /// # Errors
    /// Refuses an incompatible library, a relative path or an incomplete installation.
    pub fn with_runtime(model: M, path: impl AsRef<Path>) -> Result<Self, ChannelError> {
        Ok(Self::build(model, Api::installed(path.as_ref())?))
    }
    fn build(model: M, api: Api) -> Self {
        Self {
            voice: model.default_voice(),
            model: Arc::new(model),
            api: Arc::new(api),
            engine: Arc::new(Mutex::new(None)),
        }
    }
    async fn loaded(&self) -> Result<tokio::sync::OwnedMutexGuard<Option<Engine>>, ChannelError> {
        let mut slot = Arc::clone(&self.engine).lock_owned().await;
        if slot.is_none() {
            let model = Arc::clone(&self.model);
            let api = Arc::clone(&self.api);
            slot = tokio::task::spawn_blocking(move || -> Result<_, ChannelError> {
                *slot = Some(Engine::create(api, &model.native()?)?);
                Ok(slot)
            })
            .await??;
        }
        Ok(slot)
    }
    async fn phrase(&self, text: String, voice: String) -> Result<Audio<'static>, ChannelError> {
        let slot = self.loaded().await?;
        let model = Arc::clone(&self.model);
        let (tx, rx) = mpsc::channel(2);
        let task = tokio::task::spawn_blocking(move || -> Result<(), ChannelError> {
            if tx.is_closed() {
                return Ok(());
            }
            let engine = slot.as_ref().ok_or("TTS engine closed")?;
            let rate = u32::try_from(engine.sample_rate())?;
            let (text, config) = model.request(text, &voice, engine.num_speakers())?;
            // Some models bypass the text frontend with precomputed phonemes or tokens.
            #[cfg(feature = "linked")]
            let pre_tokenized = config.phoneme_codepoints.is_some() || config.tokens.is_some();
            #[cfg(not(feature = "linked"))]
            let pre_tokenized = false;
            if !pre_tokenized && !has_speech(&text) {
                return Ok(());
            }
            engine.generate(&text, &config, move |samples| {
                if samples.is_empty() {
                    return !tx.is_closed();
                }
                tx.blocking_send(pcm(samples, rate)).is_ok()
            })?;
            Ok(())
        });
        Ok(
            stream::unfold((rx, Some(task)), |(mut rx, mut task)| async move {
                if let Some(chunk) = rx.recv().await {
                    return Some((Ok(chunk), (rx, task)));
                }
                let err = match task.take()?.await {
                    Ok(res) => res.err(),
                    Err(e) => Some(e.into()),
                };
                err.map(|e| (Err(e), (rx, None)))
            })
            .boxed(),
        )
    }
    fn render<'a>(
        &'a self,
        text: BoxStream<'a, Result<String, ChannelError>>,
        voice: Option<&str>,
    ) -> Audio<'a> {
        let selected = voice.filter(|v| !v.is_empty()).unwrap_or(&self.voice);
        if let Err(err) = self.model.validate_voice(selected) {
            return stream::once(async move { Err(err) }).boxed();
        }
        let voice = selected.to_owned();
        let audio = text
            .and_then(move |phrase| self.phrase(phrase, voice.clone()))
            .try_flatten()
            .boxed();
        finish_audio(audio, self.model.sample_rate())
    }
}
#[expect(
    clippy::cast_possible_truncation,
    reason = "clamped normalized PCM fits in i16"
)]
fn pcm(samples: &[f32], sample_rate: u32) -> AudioChunk {
    let data = samples
        .iter()
        .flat_map(|s| ((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes())
        .collect::<Vec<_>>();
    AudioChunk {
        sample_rate,
        ..AudioChunk::new(data.into())
    }
}
impl<M: SpeechModel> TtsProvider for SherpaOnnxTtsProvider<M> {
    fn name(&self) -> &str {
        self.model.name()
    }
    fn default_voice(&self) -> Option<&str> {
        Some(&self.voice)
    }
    fn supports_sentence_synthesis(&self) -> bool {
        true
    }
    fn warmup(&self) -> VoiceFuture<'_> {
        Box::pin(async move {
            drop(self.loaded().await?);
            Ok(())
        })
    }
    fn close(&self) -> VoiceFuture<'_> {
        Box::pin(async move {
            let engine = self.engine.lock().await.take();
            tokio::task::spawn_blocking(move || drop(engine)).await?;
            Ok(())
        })
    }
    fn synthesize<'a>(
        &'a self,
        text: &'a str,
        voice: Option<&'a str>,
    ) -> VoiceFuture<'a, AudioContent> {
        Box::pin(collect_wav(self.synthesize_stream(text, voice, None), text))
    }
    fn synthesize_stream<'a>(
        &'a self,
        text: &'a str,
        voice: Option<&'a str>,
        _: Option<&'a TtsContext>,
    ) -> Audio<'a> {
        self.render(
            stream::iter(
                self.model
                    .passages(text)
                    .into_iter()
                    .filter(|part| has_speech(part))
                    .map(Ok),
            )
            .boxed(),
            voice,
        )
    }
    // Direct callers may still send raw tokens. VoiceChannel supplies approved
    // sentences to synthesize_stream through StreamingTtsAdapter instead.
    fn synthesize_stream_input<'a>(
        &'a self,
        text: BoxStream<'a, Result<String, ChannelError>>,
        voice: Option<&'a str>,
        _: Option<&'a TtsContext>,
    ) -> Audio<'a> {
        self.render(phrases(text), voice)
    }
}

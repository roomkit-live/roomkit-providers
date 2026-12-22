//! Streaming `NeuTTS` Mini speech from a local model.
//!
//! Neuphonic's library is opened where the host installed it. The provider
//! keeps the model between utterances. Dropping the returned stream stops the
//! synthesis at its next block of audio.
mod config;
mod ffi;
mod passages;

pub use config::{NeuTtsConfig, NeuralEngine};
use ffi::Engine;
use futures_util::{
    StreamExt, TryStreamExt,
    stream::{self, BoxStream},
};
use passages::{has_words, passages};
use roomkit::{
    ChannelError,
    model::AudioContent,
    voice::{AudioChunk, TtsContext, TtsProvider, VoiceFuture, VoiceInfo, filter_voices},
};
use roomkit_providers_speech::{Audio, collect_wav, finish_audio, phrases};
use std::{
    fmt,
    hash::{BuildHasher, RandomState},
    sync::{Arc, Mutex},
    thread,
};
use tokio::sync::mpsc;

/// `NeuTTS` generates mono signed 16-bit little-endian PCM at this rate.
pub const SAMPLE_RATE: u32 = 24_000;

/// A lazily loaded local model. Clones share it and speak one at a time.
#[derive(Clone)]
pub struct NeuTtsProvider {
    config: Arc<NeuTtsConfig>,
    engine: Arc<Mutex<Option<Engine>>>,
}

impl fmt::Debug for NeuTtsProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NeuTtsProvider")
            .field("language", &self.config.language)
            .finish_non_exhaustive()
    }
}

// An explicit end distinguishes success from a prematurely terminated worker.
type Frame = Result<Option<AudioChunk>, ChannelError>;

impl NeuTtsProvider {
    /// Check the options. Only warmup, voice discovery and speech open files.
    ///
    /// # Errors
    /// Unsupported language.
    pub fn new(config: NeuTtsConfig) -> Result<Self, ChannelError> {
        config.validate()?;
        Ok(Self {
            config: Arc::new(config),
            engine: Arc::default(),
        })
    }

    // Only called on blocking threads.
    fn with_engine<T>(
        &self,
        run: impl FnOnce(&mut Engine) -> Result<T, ChannelError>,
    ) -> Result<T, ChannelError> {
        let mut slot = self.engine.lock().map_err(|_| "NeuTTS engine failed")?;
        let engine = match slot.as_mut() {
            Some(engine) => engine,
            None => slot.insert(Engine::open(&self.config.files()?)?),
        };
        run(engine)
    }

    fn speak(
        &self,
        text: &str,
        voice: Option<&str>,
        output: &mpsc::UnboundedSender<Frame>,
    ) -> Result<(), ChannelError> {
        let speaker = self.config.speaker(voice)?;
        let seed = self
            .config
            .seed
            .unwrap_or_else(|| RandomState::new().hash_one(text));
        self.with_engine(|engine| {
            // The listener may have left while another utterance was spoken.
            if output.is_closed() {
                return Ok(());
            }
            engine.speak(
                &speaker,
                text,
                &self.config.language,
                seed,
                &mut |samples| output.send(Ok(Some(pcm(samples)))).is_ok(),
            )
        })
    }

    fn passage(&self, text: String, voice: Option<String>) -> Result<Audio<'static>, ChannelError> {
        // Unbounded so that a paused listener never holds the shared model. A
        // passage is at most 30 seconds, less than 1.5 MB of PCM.
        let (tx, rx) = mpsc::unbounded_channel();
        let provider = self.clone();
        // Its own thread: waiting for the model must not occupy the pool the
        // Python bridge shares.
        thread::Builder::new()
            .name("neutts-pcm".into())
            .spawn(move || {
                let result = provider.speak(&text, voice.as_deref(), &tx);
                drop(tx.send(result.map(|()| None)));
            })?;
        Ok(stream::try_unfold(rx, |mut rx| async move {
            let frame = rx
                .recv()
                .await
                .ok_or("NeuTTS synthesis stopped unexpectedly")??;
            Ok(frame.map(|chunk| (chunk, rx)))
        })
        .boxed())
    }

    fn render<'a>(
        &'a self,
        input: BoxStream<'a, Result<String, ChannelError>>,
        voice: Option<&str>,
    ) -> Audio<'a> {
        let voice = voice.filter(|v| !v.is_empty()).map(str::to_owned);
        let frames = input
            .and_then(move |text| std::future::ready(self.passage(text, voice.clone())))
            .try_flatten()
            .boxed();
        finish_audio(frames, SAMPLE_RATE)
    }
}

#[expect(clippy::cast_possible_truncation, reason = "clamped PCM fits in i16")]
fn pcm(samples: &[f32]) -> AudioChunk {
    let data = samples
        .iter()
        .flat_map(|s| ((s.clamp(-1., 1.) * 32767.) as i16).to_le_bytes())
        .collect::<Vec<_>>();
    AudioChunk {
        sample_rate: SAMPLE_RATE,
        ..AudioChunk::new(data.into())
    }
}

impl TtsProvider for NeuTtsProvider {
    fn name(&self) -> &'static str {
        "NeuTTS"
    }

    fn default_voice(&self) -> Option<&str> {
        self.config.voice.as_deref().filter(|v| !v.is_empty())
    }

    fn supports_sentence_synthesis(&self) -> bool {
        true
    }

    fn warmup(&self) -> VoiceFuture<'_> {
        let provider = self.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                provider.config.speaker(None)?;
                provider.with_engine(|_| Ok(()))
            })
            .await?
        })
    }

    fn close(&self) -> VoiceFuture<'_> {
        let engine = Arc::clone(&self.engine);
        Box::pin(async move {
            tokio::task::spawn_blocking(move || -> Result<(), ChannelError> {
                let old = engine.lock().map_err(|_| "NeuTTS engine failed")?.take();
                drop(old);
                Ok(())
            })
            .await?
        })
    }

    fn list_voices<'a>(
        &'a self,
        language: Option<&'a str>,
        gender: Option<&'a str>,
        query: Option<&'a str>,
    ) -> VoiceFuture<'a, Vec<VoiceInfo>> {
        let config = Arc::clone(&self.config);
        Box::pin(async move {
            let voices = tokio::task::spawn_blocking(move || config.catalog()).await??;
            Ok(filter_voices(voices, language, gender, query))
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
        let input = passages(text, &self.config.language);
        self.render(stream::iter(input.into_iter().map(Ok)).boxed(), voice)
    }

    // Direct callers may still send raw tokens. VoiceChannel supplies approved
    // sentences to synthesize_stream through StreamingTtsAdapter instead.
    fn synthesize_stream_input<'a>(
        &'a self,
        text: BoxStream<'a, Result<String, ChannelError>>,
        voice: Option<&'a str>,
        _: Option<&'a TtsContext>,
    ) -> Audio<'a> {
        let input = phrases(text).try_filter(|phrase| std::future::ready(has_words(phrase)));
        self.render(input.boxed(), voice)
    }
}

//! Local streaming and offline speech recognition.
#[cfg(feature = "linked")]
mod config;
#[cfg(feature = "linked")]
pub use config::SherpaOnnxSttConfig;
mod decoder;
use crate::ffi::stt as ffi;
mod options;
mod qwen3;
pub use options::{SherpaOnnxSttMode, SherpaOnnxSttOptions};
#[cfg(feature = "linked")]
mod model;
#[cfg(feature = "linked")]
pub(crate) use model::transducer;

mod session;
use decoder::Decoder;
use ffi::{Api, Model};
use futures_util::{
    StreamExt, TryStreamExt,
    stream::{self, BoxStream},
};
use roomkit::{
    ChannelError,
    voice::{AudioChunk, SttAudio, SttProvider, TranscriptionResult, VoiceFuture},
};
use session::{Session, validate};
use std::{fmt, path::Path, sync::Arc};
use tokio::sync::Mutex;

const BLOCK_BYTES: usize = 3200;

type Audio<'a> = BoxStream<'a, Result<AudioChunk, ChannelError>>;
type Results<'a> = BoxStream<'a, Result<TranscriptionResult, ChannelError>>;

/// Local speech recognition with one independent decoder per input stream.
pub struct SherpaOnnxSttProvider {
    state: Mutex<State>,
    options: Arc<SherpaOnnxSttOptions>,
    #[cfg(feature = "linked")]
    verified: Option<SherpaOnnxSttConfig>,
}

enum State {
    Cold(Arc<Api>),
    Loaded(Arc<Model>),
    Closed,
}

impl fmt::Debug for SherpaOnnxSttProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SherpaOnnxSttProvider")
            .finish_non_exhaustive()
    }
}

impl SherpaOnnxSttProvider {
    /// Load the French Kroko Zipformer from its extracted catalog directory.
    /// The model expects mono PCM16 and runs on CPU.
    ///
    /// # Errors
    /// Returns an error if any required file is missing or incompatible.
    #[cfg(feature = "linked")]
    pub fn kroko_fr(directory: impl AsRef<Path>) -> Result<Self, ChannelError> {
        Self::new(SherpaOnnxSttConfig::kroko_fr()?, directory)
    }

    /// Load a trusted 16 kHz streaming transducer. Relative model paths resolve under `directory`.
    ///
    /// # Errors
    /// Returns an error for invalid settings, missing files, checksum mismatches, or a failure
    /// reported by the native constructor. An incompatible graph with a matching digest can
    /// terminate the process inside sherpa-onnx. Validate new export definitions in a separate
    /// process before loading them into a service.
    #[cfg(feature = "linked")]
    pub fn new(
        config: SherpaOnnxSttConfig,
        directory: impl AsRef<Path>,
    ) -> Result<Self, ChannelError> {
        config.resolve(None)?;
        let options = SherpaOnnxSttOptions::verified(&config, directory.as_ref())?;
        let model = Model::load(Arc::new(Api::linked()), &options)?;
        Ok(Self {
            state: Mutex::new(State::Loaded(Arc::new(model))),
            options: Arc::new(options),
            verified: Some(config),
        })
    }

    /// Use trusted local model files with the linked runtime. Loading is lazy.
    ///
    /// # Errors
    /// Returns an error for invalid recognition settings.
    #[cfg(feature = "linked")]
    pub fn from_options(options: SherpaOnnxSttOptions) -> Result<Self, ChannelError> {
        Self::lazy(options, Api::linked())
    }

    /// Use an installed sherpa-onnx 2.0.4 C library and trusted local models.
    /// The absolute library path must come from the application installation.
    /// Never accept a library or model from an untrusted request.
    ///
    /// # Errors
    /// Returns an error for invalid settings, missing symbols or an incompatible runtime.
    pub fn with_runtime(
        options: SherpaOnnxSttOptions,
        library: impl AsRef<Path>,
    ) -> Result<Self, ChannelError> {
        Self::lazy(options, Api::installed(library.as_ref())?)
    }

    fn lazy(options: SherpaOnnxSttOptions, api: Api) -> Result<Self, ChannelError> {
        options.validate()?;
        Ok(Self {
            state: Mutex::new(State::Cold(Arc::new(api))),
            options: Arc::new(options),
            #[cfg(feature = "linked")]
            verified: None,
        })
    }

    async fn model(&self) -> Result<Arc<Model>, ChannelError> {
        let mut state = self.state.lock().await;
        match &*state {
            State::Closed => Err("SherpaOnnxSTT is closed".into()),
            State::Loaded(model) => Ok(Arc::clone(model)),
            State::Cold(api) => {
                let api = Arc::clone(api);
                let options = Arc::clone(&self.options);
                let model = Arc::new(
                    tokio::task::spawn_blocking(move || Model::load(api, &options)).await??,
                );
                *state = State::Loaded(Arc::clone(&model));
                Ok(model)
            }
        }
    }

    fn result_language(&self) -> Option<String> {
        #[cfg(feature = "linked")]
        if let Some(config) = &self.verified {
            return config.result_language();
        }
        None
    }

    fn verified_export(&self) -> bool {
        #[cfg(feature = "linked")]
        return self.verified.is_some();
        #[cfg(not(feature = "linked"))]
        false
    }

    async fn session<'a>(
        &self,
        audio: Audio<'a>,
        language: Option<&str>,
        streaming: bool,
    ) -> Result<Session<'a>, ChannelError> {
        if !self.supports_streaming() {
            return Err(input_error(
                "offline Sherpa-ONNX models require transcribe()",
            ));
        }
        #[cfg(feature = "linked")]
        let language = if let Some(config) = &self.verified {
            Some(config.resolve(language)?)
        } else {
            language
        };
        let prompt = self.supports_language_override().then(|| {
            language
                .filter(|s| !s.is_empty())
                .unwrap_or(&self.options.stream_language)
        });
        let label = "Sherpa-ONNX";
        #[cfg(feature = "linked")]
        let label = self
            .verified
            .as_ref()
            .map_or(label, SherpaOnnxSttConfig::name);
        let decoder = Decoder::new(
            self.model().await?,
            &self.options,
            label,
            prompt,
            self.result_language(),
            streaming || self.verified_export(),
        )?;
        Ok(Session::new(audio, decoder, self.verified_export()))
    }
}

impl SttProvider for SherpaOnnxSttProvider {
    fn name(&self) -> &'static str {
        "SherpaOnnxSTT"
    }
    fn supports_streaming(&self) -> bool {
        self.options.online()
    }
    fn supports_language_override(&self) -> bool {
        self.options.mode == SherpaOnnxSttMode::Qwen3Asr
            || (self.options.online() && !self.options.stream_language.is_empty())
    }
    fn supports_speech_end(&self) -> bool {
        self.options.online() && self.options.enable_endpoint_detection
    }
    fn keeps_stream_across_turns(&self) -> bool {
        self.supports_speech_end()
    }
    fn supports_batch_previews(&self) -> bool {
        !self.options.online()
    }

    fn warmup(&self) -> VoiceFuture<'_> {
        Box::pin(async { self.model().await.map(drop) })
    }

    fn close(&self) -> VoiceFuture<'_> {
        Box::pin(async {
            *self.state.lock().await = State::Closed;
            Ok(())
        })
    }

    fn transcribe_stream<'a>(&'a self, audio: Audio<'a>, language: Option<&'a str>) -> Results<'a> {
        stream::once(async move {
            self.session(audio, language, true)
                .await
                .map(|s| stream::try_unfold(s, Session::next))
        })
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
                    let mut chunk = AudioChunk::new(f.data);
                    chunk.sample_rate = f.sample_rate;
                    chunk.channels = f.channels;
                    chunk
                }
                SttAudio::Frame(_) | SttAudio::Content(_) => {
                    return Err(input_error("Sherpa-ONNX STT expects decoded PCM16 audio"));
                }
            };
            validate(&chunk, self.verified_export())?;
            if !self.options.online() {
                let prompt = self.options.passage_language(language)?;
                let model = self.model().await?;
                if chunk.data.is_empty() {
                    return Ok(TranscriptionResult::new(""));
                }
                let text = tokio::task::spawn_blocking(move || {
                    model.transcribe(
                        i32::try_from(chunk.sample_rate)?,
                        &decoder::samples(&chunk),
                        prompt,
                    )
                })
                .await??;
                return Ok(TranscriptionResult::new(text.trim()));
            }
            let session = self
                .session(stream::iter([Ok(chunk)]).boxed(), language, false)
                .await?;
            let mut results = stream::try_unfold(session, Session::next).boxed();
            let mut turns = Vec::new();
            while let Some(result) = results.try_next().await? {
                if result.is_final {
                    turns.push(result.text);
                }
            }
            Ok(TranscriptionResult {
                language: self.result_language(),
                ..TranscriptionResult::new(turns.join(" "))
            })
        })
    }
}

fn input_error(message: &'static str) -> ChannelError {
    std::io::Error::new(std::io::ErrorKind::InvalidInput, message).into()
}

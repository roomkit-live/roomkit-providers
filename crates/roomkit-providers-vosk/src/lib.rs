//! Speech recognition in the process with [Vosk](https://alphacephei.com/vosk/),
//! free or limited to a list of phrases.
mod ffi;
mod session;

use ffi::{Api, Model, Recognizer};
use futures_util::{
    StreamExt, TryStreamExt,
    stream::{self, BoxStream},
};
use roomkit::{
    ChannelError,
    voice::{AudioChunk, SttAudio, SttProvider, TranscriptionResult, VoiceFuture},
};
use serde::Deserialize;
use session::{Ear, Session, UNKNOWN};
use std::{
    ffi::CString,
    fmt,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::{sync::Mutex, task::spawn_blocking};

/// What the recognizer hears, in samples per second.
const RATE: f32 = 16_000.0;

/// Recognition settings shared by Rust and Python.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VoskSttOptions {
    /// The only phrases to listen for, in words that the model knows. Anything
    /// else is heard as nothing. Leave it empty to recognize free speech.
    pub phrases: Vec<String>,
    /// Hear nothing where Vosk gives a word less than this confidence, from 0 to 1.
    pub min_confidence: f64,
}

/// Provider failures omit local paths and partial transcripts.
#[derive(Debug, thiserror::Error)]
pub enum VoskError {
    /// An invalid path or option.
    #[error("invalid Vosk setting: {0}")]
    Configuration(&'static str),
    /// The library could not be opened, or is not Vosk.
    #[error("cannot open the Vosk library")]
    Library,
    /// The weights could not be opened.
    #[error("cannot load the Vosk model")]
    Model,
    /// The model has a graph of the whole language, as the large ones do.
    #[error("this Vosk model cannot be limited to phrases: use a small one, without HCLG.fst")]
    FixedModel,
    /// A phrase has a word that the model cannot hear.
    #[error("the Vosk model does not know the word {0:?}")]
    Word(String),
    /// Audio outside the recognizer's input contract.
    #[error("Vosk expects mono 16 kHz PCM16")]
    Audio,
    /// The recognizer stopped before a complete transcript.
    #[error("Vosk transcription failed")]
    Inference,
    /// The recognizer was closed.
    #[error("the Vosk recognizer is closed")]
    Closed,
}

/// One Vosk model on CPU, shared by the utterances of every stream.
pub struct VoskSttProvider {
    api: Arc<Api>,
    model_dir: PathBuf,
    phrases: Vec<Vec<String>>,
    min_confidence: f64,
    state: Mutex<State>,
}

enum State {
    Pending,
    Loaded(Loaded),
    Closed,
}

#[derive(Clone)]
struct Loaded {
    model: Arc<Model>,
    /// The phrases, as Vosk reads them.
    grammar: Option<Arc<CString>>,
}

impl fmt::Debug for VoskSttProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VoskSttProvider")
            .field("phrases", &self.phrases.len())
            .field("min_confidence", &self.min_confidence)
            .finish_non_exhaustive()
    }
}

impl VoskSttProvider {
    /// Open the C library of Vosk and configure the folder of an extracted
    /// model. The model loads on warmup or first speech.
    ///
    /// `library` is the absolute path of `libvosk`, or on Android its file
    /// name among the libraries of the application. It must come from the
    /// application's installation, never from a request.
    ///
    /// # Errors
    /// Returns an error for an invalid path or option, and for a library that
    /// cannot be opened or misses a function.
    pub fn new(
        library: impl AsRef<Path>,
        model_dir: impl Into<PathBuf>,
        options: &VoskSttOptions,
    ) -> Result<Self, VoskError> {
        use VoskError::Configuration;
        let (library, model_dir) = (library.as_ref(), model_dir.into());
        let packaged = cfg!(target_os = "android") && library.components().count() == 1;
        if !library.is_absolute() && !packaged {
            return Err(Configuration("expected the absolute path of the library"));
        }
        if model_dir.as_os_str().is_empty() {
            return Err(Configuration("the folder of a model is required"));
        }
        if !(0.0..=1.0).contains(&options.min_confidence) {
            return Err(Configuration("min_confidence must be between 0 and 1"));
        }
        Ok(Self {
            phrases: phrases(&options.phrases)?,
            api: Arc::new(Api::open(library)?),
            model_dir,
            min_confidence: options.min_confidence,
            state: Mutex::new(State::Pending),
        })
    }

    async fn loaded(&self) -> Result<Loaded, ChannelError> {
        // Held while loading: utterances that arrive meanwhile wait for one load.
        let mut state = self.state.lock().await;
        match &*state {
            State::Loaded(loaded) => return Ok(loaded.clone()),
            State::Closed => return Err(VoskError::Closed.into()),
            State::Pending => {}
        }
        let (api, directory) = (Arc::clone(&self.api), self.model_dir.clone());
        let phrases = self.phrases.clone();
        let loaded = spawn_blocking(move || load(api, &directory, &phrases)).await??;
        *state = State::Loaded(loaded.clone());
        Ok(loaded)
    }

    async fn session<'a>(
        &self,
        audio: BoxStream<'a, Result<AudioChunk, ChannelError>>,
    ) -> Result<Session<'a>, ChannelError> {
        let Loaded { model, grammar } = self.loaded().await?;
        let limited = grammar.is_some();
        // Vosk builds the graph of the phrases here.
        let recognizer =
            spawn_blocking(move || Recognizer::new(model, RATE, grammar.as_deref().map(|g| &**g)))
                .await??;
        let ear = Ear {
            recognizer,
            limited,
            min_confidence: self.min_confidence,
            last_partial: String::new(),
        };
        Ok(Session::new(audio, ear))
    }
}

/// The words of each phrase. Vosk crashes or hears anything where one is empty.
fn phrases(phrases: &[String]) -> Result<Vec<Vec<String>>, VoskError> {
    let words =
        |phrase: &String| -> Vec<_> { phrase.split_whitespace().map(str::to_owned).collect() };
    let phrases: Vec<_> = phrases.iter().map(words).collect();
    // The model has entries of its own, such as `[unk]`, `<eps>` and `#0`.
    let mark = |word: &String| word.starts_with(['[', '<', '#', '!']);
    if phrases.iter().any(Vec::is_empty) || phrases.iter().flatten().any(mark) {
        return Err(VoskError::Configuration("a phrase holds words only"));
    }
    Ok(phrases)
}

fn load(api: Arc<Api>, directory: &Path, phrases: &[Vec<String>]) -> Result<Loaded, VoskError> {
    let model = Arc::new(Model::load(api, directory)?);
    if phrases.is_empty() {
        return Ok(Loaded {
            model,
            grammar: None,
        });
    }
    // With a graph of the whole language, Vosk ignores the list and hears anything.
    let whole = ["graph/HCLG.fst", "HCLG.fst"];
    if whole.iter().any(|graph| directory.join(graph).is_file()) {
        return Err(VoskError::FixedModel);
    }
    let mut list = Vec::with_capacity(phrases.len() + 1);
    for phrase in phrases {
        let words: Result<Vec<_>, _> = phrase.iter().map(|word| known(&model, word)).collect();
        list.push(words?.join(" "));
    }
    // Something for the other words to be heard as.
    list.push(UNKNOWN.to_owned());
    let list = serde_json::to_string(&list).map_err(|_| VoskError::Model)?;
    let grammar = CString::new(list).map_err(|_| VoskError::Model)?;
    Ok(Loaded {
        model,
        grammar: Some(Arc::new(grammar)),
    })
}

/// A word as the model writes it, most often in lower case.
fn known(model: &Model, word: &str) -> Result<String, VoskError> {
    [word.to_owned(), word.to_lowercase()]
        .into_iter()
        .find(|word| model.knows(word))
        .ok_or_else(|| VoskError::Word(word.to_owned()))
}

impl SttProvider for VoskSttProvider {
    fn supports_streaming(&self) -> bool {
        true
    }

    fn supports_speech_end(&self) -> bool {
        true
    }

    fn keeps_stream_across_turns(&self) -> bool {
        true
    }

    fn transcribe<'a>(
        &'a self,
        audio: SttAudio,
        _: Option<&'a str>,
    ) -> VoiceFuture<'a, TranscriptionResult> {
        Box::pin(async move {
            let chunk = match audio {
                SttAudio::Chunk(chunk) => chunk,
                SttAudio::Frame(frame) if frame.sample_width == 2 => AudioChunk {
                    sample_rate: frame.sample_rate,
                    channels: frame.channels,
                    ..AudioChunk::new(frame.data)
                },
                SttAudio::Content(_) | SttAudio::Frame(_) => return Err(VoskError::Audio.into()),
            };
            let session = self.session(stream::iter([Ok(chunk)]).boxed()).await?;
            let mut results = stream::try_unfold(session, Session::next).boxed();
            // A silence inside the passage gives several results.
            let mut all = TranscriptionResult::new("");
            while let Some(result) = results.try_next().await? {
                if !result.is_final || result.text.is_empty() {
                    continue;
                }
                if !all.text.is_empty() {
                    all.text.push(' ');
                }
                all.text.push_str(&result.text);
                all.words.extend(result.words);
                all.confidence = [all.confidence, result.confidence]
                    .into_iter()
                    .flatten()
                    .reduce(f64::min);
            }
            Ok(all)
        })
    }

    fn transcribe_stream<'a>(
        &'a self,
        audio: BoxStream<'a, Result<AudioChunk, ChannelError>>,
        _: Option<&'a str>,
    ) -> BoxStream<'a, Result<TranscriptionResult, ChannelError>> {
        stream::once(async move {
            let session = self.session(audio).await?;
            Ok::<_, ChannelError>(stream::try_unfold(session, Session::next))
        })
        .try_flatten()
        .boxed()
    }

    fn warmup(&self) -> VoiceFuture<'_> {
        Box::pin(async { self.loaded().await.map(drop) })
    }

    fn close(&self) -> VoiceFuture<'_> {
        Box::pin(async {
            *self.state.lock().await = State::Closed;
            Ok(())
        })
    }
}

//! Wake phrases chosen at run time, without training a model for each one.
mod phonemes;
mod stream;

use crate::stt::{SherpaOnnxSttConfig, transducer};
use phonemes::phonemes;
use roomkit::{
    ChannelError,
    voice::{AudioFrame, WakeWordDetection, WakeWordDetector},
};
use sherpa_onnx::{OnlineRecognizer, OnlineRecognizerConfig};
use std::{
    collections::HashMap,
    fmt,
    io::Write,
    path::Path,
    sync::{Arc, Mutex, PoisonError},
};
use stream::{Model, Phrase, Stream};

/// Fewer sounds than this occur by chance in ordinary speech.
const MIN_PHONEMES: usize = 5;

/// Sensitivity of the wake phrase detector.
#[derive(Debug, Clone)]
pub struct SherpaOnnxWakeWordConfig {
    /// Largest accepted difference in sound, as a fraction of the phrase.
    pub max_distance: f64,
    /// How strongly recognition favors the phrases. Zero turns this off.
    pub boost: f32,
}
impl Default for SherpaOnnxWakeWordConfig {
    fn default() -> Self {
        Self {
            max_distance: 0.125,
            boost: 1.5,
        }
    }
}
impl SherpaOnnxWakeWordConfig {
    fn validate(&self) -> Result<(), ChannelError> {
        if !(0.0..1.0).contains(&self.max_distance) {
            return Err("the wake word distance must be at least 0 and below 1".into());
        }
        if !(0.0..=10.0).contains(&self.boost) {
            return Err("the wake word boost must be between 0 and 10".into());
        }
        Ok(())
    }
}

struct State {
    model: Arc<Model>,
    streams: HashMap<String, Arc<Mutex<Stream>>>,
}

/// Local detector of French wake phrases on the Kroko streaming recognizer.
///
/// It transcribes on CPU and compares the sound of the words with each phrase.
/// Frames are mono or stereo PCM16 at any rate.
pub struct SherpaOnnxWakeWordDetector {
    state: Mutex<Option<State>>,
}
impl fmt::Debug for SherpaOnnxWakeWordDetector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SherpaOnnxWakeWordDetector")
            .finish_non_exhaustive()
    }
}
impl SherpaOnnxWakeWordDetector {
    /// Listen for these phrases with the French Kroko model of RoomKit's catalog.
    ///
    /// # Errors
    /// Returns an error for a phrase that is too short or holds anything but words,
    /// for invalid settings, and for missing or incompatible model files.
    pub fn kroko_fr<P: AsRef<str>>(
        directory: impl AsRef<Path>,
        phrases: &[P],
        config: &SherpaOnnxWakeWordConfig,
    ) -> Result<Self, ChannelError> {
        config.validate()?;
        let phrases = phrases
            .iter()
            .map(|p| phrase(p.as_ref()))
            .collect::<Result<Vec<_>, _>>()?;
        if phrases.is_empty() {
            return Err("name at least one wake phrase".into());
        }
        let boosted = config.boost > 0.0;
        let hotwords = phrases
            .iter()
            .filter(|_| boosted)
            .flat_map(|p| spellings(&p.text))
            .collect::<Vec<_>>()
            .join("/");
        let model = Model {
            recognizer: open(directory.as_ref(), config.boost)?,
            phrases,
            hotwords,
            max_distance: config.max_distance,
        };
        Ok(Self {
            state: Mutex::new(Some(State {
                model: Arc::new(model),
                streams: HashMap::new(),
            })),
        })
    }

    fn with_state<T>(&self, run: impl FnOnce(&mut State) -> T) -> Option<T> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.as_mut().map(run)
    }

    fn stream(&self, id: &str, rate: u32) -> Result<Arc<Mutex<Stream>>, ChannelError> {
        self.with_state(|state| {
            if let Some(stream) = state.streams.get(id) {
                return Ok(Arc::clone(stream));
            }
            let stream = Stream::new(Arc::clone(&state.model), rate)?;
            let stream = Arc::new(Mutex::new(stream));
            state.streams.insert(id.into(), Arc::clone(&stream));
            Ok(stream)
        })
        .ok_or("the wake word detector is closed")?
    }
}
impl WakeWordDetector for SherpaOnnxWakeWordDetector {
    fn name(&self) -> &'static str {
        "SherpaOnnxWakeWord"
    }
    fn process(
        &self,
        frame: &AudioFrame,
        stream: &str,
    ) -> Result<Option<WakeWordDetection>, ChannelError> {
        let sample = usize::from(frame.channels) * 2;
        if frame.sample_width != 2
            || !matches!(frame.channels, 1 | 2)
            || !frame.data.len().is_multiple_of(sample)
        {
            return Err("the wake word detector requires mono or stereo PCM16".into());
        }
        let detection = self
            .stream(stream, frame.sample_rate)?
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .process(frame)?;
        if detection.is_some() {
            // The same words must not be reported again with the next frame.
            self.reset(stream);
        }
        Ok(detection)
    }
    fn reset(&self, stream: &str) {
        self.with_state(|state| state.streams.remove(stream));
    }
    fn close(&self) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }
}

fn phrase(text: &str) -> Result<Phrase, ChannelError> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if !text
        .chars()
        .all(|c| c.is_alphabetic() || matches!(c, ' ' | '\'' | '’' | '-'))
    {
        return Err(format!("write the wake phrase {text:?} in words only").into());
    }
    let phonemes = phonemes(&text);
    if phonemes.len() < MIN_PHONEMES {
        return Err(format!("the wake phrase {text:?} is too short").into());
    }
    Ok(Phrase { text, phonemes })
}

/// The ways Kroko may write a phrase. It hears the greeting "hey" as "Et".
fn spellings(phrase: &str) -> Vec<String> {
    let words: Vec<_> = phrase.split(' ').map(capitalized).collect();
    let Some((first, rest)) = words.split_first() else {
        return Vec::new();
    };
    if rest.is_empty() {
        return vec![first.clone()];
    }
    let rest = rest.join(" ");
    let openings = match first.as_str() {
        "Hey" | "Hé" => vec!["Et", "Hey"],
        other => vec![other],
    };
    openings
        .iter()
        .flat_map(|first| [format!("{first} {rest}"), format!("{first}, {rest}")])
        .collect()
}

fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

fn open(directory: &Path, boost: f32) -> Result<OnlineRecognizer, ChannelError> {
    let definition = SherpaOnnxSttConfig::kroko_fr()?;
    let mut model_config = transducer(directory, &definition)?;
    // One core is enough for a model that runs all day.
    model_config.num_threads = 1;
    let vocabulary = pieces(model_config.tokens.as_deref().unwrap_or_default())?;
    if boost > 0.0 {
        model_config.modeling_unit = Some("bpe".into());
        model_config.bpe_vocab = vocabulary.path().to_str().map(Into::into);
    }
    let method = if boost > 0.0 {
        "modified_beam_search"
    } else {
        "greedy_search"
    };
    OnlineRecognizer::create(&OnlineRecognizerConfig {
        model_config,
        decoding_method: Some(method.into()),
        max_active_paths: 4,
        hotwords_score: boost,
        enable_endpoint: true,
        rule1_min_trailing_silence: 5.0,
        rule2_min_trailing_silence: 1.6,
        rule3_min_utterance_length: 30.0,
        ..Default::default()
    })
    .ok_or_else(|| "cannot open the Kroko wake word model".into())
}

/// The export has no piece vocabulary. Token order stands in for the scores.
fn pieces(tokens: &str) -> Result<tempfile::NamedTempFile, ChannelError> {
    let mut file = tempfile::Builder::new()
        .prefix("roomkit-kroko-")
        .suffix(".vocab")
        .tempfile()?;
    for line in std::fs::read_to_string(tokens)?.lines() {
        if let Some((piece, id)) = line.rsplit_once(' ')
            && !piece.is_empty()
            && !piece.starts_with('<')
        {
            writeln!(file, "{piece}\t-{id}")?;
        }
    }
    file.flush()?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phrases_are_checked_before_the_model_is_opened() {
        let open = |phrases: &[&str]| {
            SherpaOnnxWakeWordDetector::kroko_fr(
                "missing",
                phrases,
                &SherpaOnnxWakeWordConfig::default(),
            )
            .unwrap_err()
            .to_string()
        };
        assert!(open(&[]).contains("at least one"));
        assert!(open(&["salut"]).contains("too short"));
        assert!(open(&["ok marcel/2"]).contains("words only"));
        assert!(open(&["salut marcel"]).contains("encoder.onnx"));
    }

    #[test]
    fn invalid_sensitivity_is_refused() {
        for config in [
            SherpaOnnxWakeWordConfig {
                max_distance: 1.0,
                ..Default::default()
            },
            SherpaOnnxWakeWordConfig {
                max_distance: f64::NAN,
                ..Default::default()
            },
            SherpaOnnxWakeWordConfig {
                boost: -1.0,
                ..Default::default()
            },
        ] {
            assert!(config.validate().is_err(), "{config:?}");
        }
    }

    #[test]
    fn a_greeting_is_boosted_as_kroko_writes_it() {
        assert_eq!(
            spellings("hey alexa"),
            ["Et Alexa", "Et, Alexa", "Hey Alexa", "Hey, Alexa"]
        );
        assert_eq!(spellings("ordinateur"), ["Ordinateur"]);
    }
}

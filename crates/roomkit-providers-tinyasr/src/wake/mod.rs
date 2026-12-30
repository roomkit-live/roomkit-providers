//! Wake phrases chosen at run time, without training a model for each one.
mod activity;
mod stream;

use crate::{TinyAsrError, VAD_FILE};
use roomkit::{
    ChannelError,
    voice::{AudioFrame, WakeWordDetection, WakeWordDetector},
};
use roomkit_providers_speech::wake::{WakeAudio, WakePhrase};
use std::{
    collections::HashMap,
    fmt,
    path::Path,
    sync::{Arc, Mutex, PoisonError},
};
use stream::{Model, Stream};
use tinyasr::{Models, Vad};

/// The pack that holds French.
const FRENCH: &str = "fr-de.tzf";

/// Sensitivity of the wake phrase detector.
#[derive(Debug, Clone)]
pub struct TinyAsrWakeWordConfig {
    /// Largest accepted difference in sound, as a fraction of the phrase.
    pub max_distance: f64,
    /// How strongly recognition favors the phrases. Zero turns this off.
    pub boost: f32,
}
impl Default for TinyAsrWakeWordConfig {
    fn default() -> Self {
        Self {
            max_distance: 0.125,
            boost: 3.0,
        }
    }
}
impl TinyAsrWakeWordConfig {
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

/// Local detector of French wake phrases on the `TinyASR` recognizer.
///
/// Voice activity detection runs all the time. Recognition runs on speech alone, on
/// one CPU core, and the sound of the words is compared with each phrase. Frames are
/// mono or stereo PCM16 at any rate.
pub struct TinyAsrWakeWordDetector {
    state: Mutex<Option<State>>,
}
impl fmt::Debug for TinyAsrWakeWordDetector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TinyAsrWakeWordDetector")
            .finish_non_exhaustive()
    }
}
impl TinyAsrWakeWordDetector {
    /// Listen for these phrases with the French and German pack of `RoomKit`'s catalog.
    ///
    /// # Errors
    /// Returns an error for a phrase that is too short or holds anything but words,
    /// for invalid settings, and for missing or incompatible model files.
    pub fn french<P: AsRef<str>>(
        directory: impl AsRef<Path>,
        phrases: &[P],
        config: &TinyAsrWakeWordConfig,
    ) -> Result<Self, ChannelError> {
        config.validate()?;
        let phrases = WakePhrase::parse_all(phrases)?;
        let directory = directory.as_ref();
        let (recognizer, vad) =
            open(&directory.join(FRENCH), &directory.join(VAD_FILE)).ok_or(TinyAsrError::Model)?;
        let model = Model {
            recognizer,
            vad,
            phrases,
            boost: config.boost,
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
impl WakeWordDetector for TinyAsrWakeWordDetector {
    fn name(&self) -> &'static str {
        "TinyAsrWakeWord"
    }
    fn process(
        &self,
        frame: &AudioFrame,
        stream: &str,
    ) -> Result<Option<WakeWordDetection>, ChannelError> {
        WakeAudio::check(frame)?;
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

/// One core is enough for a model that runs all day: the default of the recognizer.
fn open(pack: &Path, vad: &Path) -> Option<(Models, Vad)> {
    let recognizer = Models::load_file(pack, vad).ok()?;
    let vad = Vad::from_onnx(&std::fs::read(vad).ok()?).ok()?;
    Some((recognizer, vad))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phrases_and_sensitivity_are_checked_before_the_model_is_opened() {
        let open = |phrases: &[&str], config: &TinyAsrWakeWordConfig| {
            TinyAsrWakeWordDetector::french("missing", phrases, config)
                .unwrap_err()
                .to_string()
        };
        let default = TinyAsrWakeWordConfig::default();
        assert!(open(&[], &default).contains("at least one"));
        assert!(open(&["salut"], &default).contains("too short"));
        assert!(open(&["salut marcel"], &default).contains("TinyASR pack"));
        for config in [
            TinyAsrWakeWordConfig {
                max_distance: 1.0,
                ..Default::default()
            },
            TinyAsrWakeWordConfig {
                max_distance: f64::NAN,
                ..Default::default()
            },
            TinyAsrWakeWordConfig {
                boost: -1.0,
                ..Default::default()
            },
        ] {
            assert!(open(&["salut marcel"], &config).contains("must be"));
        }
    }
}

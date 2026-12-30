//! Voice activity and recent audio of one microphone.
use super::activity::{Activity, BLOCK, Heard, Reading};
use roomkit::{
    ChannelError,
    voice::{AudioFrame, WakeWordDetection},
};
use roomkit_providers_speech::wake::{
    HeardWord, WakeAudio, WakeMatch, WakePhrase, find_wake_phrase,
};
use std::{sync::Arc, time::Instant};
use tinyasr::{DEFAULT_BEAM, Models, Transcription, Vad, VadState};

/// Audio kept for recognition, in samples: as far back as a phrase can begin.
const RECENT: usize = 64_000;
/// Audio kept after a pause, in samples: voice activity is noticed a little late.
const LEAD: usize = 4_800;
/// The last word heard may be the beginning of a longer one, until this long after
/// its end, in seconds.
const WORD_END: f64 = 0.2;
/// Boosting can turn other words into the phrase. Without it, an invented name comes out
/// as the nearest French words, "ok nova" as "ok, on va": what is heard then may differ
/// from the phrase this many times more.
const UNBOOSTED_DISTANCE: f64 = 3.0;
/// The same while the speech goes on: closer, the phrase needs no second reading.
const UNBOOSTED_FIRST_DISTANCE: f64 = 2.0;
/// The two readings may place the phrase this far apart, in seconds.
const PLACE_MARGIN: f64 = 0.3;

/// The loaded models and what they listen for, shared by every stream.
pub(super) struct Model {
    pub(super) recognizer: Models,
    pub(super) vad: Vad,
    pub(super) phrases: Vec<WakePhrase>,
    pub(super) boost: f32,
    pub(super) max_distance: f64,
}

pub(super) struct Stream {
    model: Arc<Model>,
    audio: WakeAudio,
    /// Samples that do not fill a block yet.
    pending: Vec<f32>,
    recent: Vec<f32>,
    vad: VadState,
    activity: Activity,
}

impl Stream {
    pub(super) fn new(model: Arc<Model>, source_rate: u32) -> Result<Self, ChannelError> {
        Ok(Self {
            model,
            audio: WakeAudio::new(source_rate)?,
            pending: Vec::new(),
            recent: Vec::new(),
            vad: VadState::new(),
            activity: Activity::default(),
        })
    }

    pub(super) fn process(
        &mut self,
        frame: &AudioFrame,
    ) -> Result<Option<WakeWordDetection>, ChannelError> {
        let samples = self.audio.push(frame)?;
        self.pending.extend(samples);
        if !self.listen() {
            return Ok(None);
        }
        let model = Arc::clone(&self.model);
        let now = self.audio.seconds();
        let started = Instant::now();
        let found = self.recognize(&model, now)?;
        self.activity.took(started.elapsed());
        Ok(found.map(|found| WakeWordDetection {
            phrase: found.phrase.text().into(),
            confidence: Some(1.0 - found.distance),
            elapsed_ms: (now - found.start).max(0.0) * 1000.0,
        }))
    }

    /// Follow voice activity in the audio that arrived. True when it is time to
    /// recognize the recent audio.
    fn listen(&mut self) -> bool {
        let mut due = false;
        let (blocks, rest) = self.pending.as_chunks::<BLOCK>();
        for block in blocks {
            let voice = self.model.vad.chunk(&mut self.vad, block);
            due |= self.activity.hear(voice);
            self.recent.extend_from_slice(block);
            let kept = if self.activity.paused() { LEAD } else { RECENT };
            self.recent.drain(..self.recent.len().saturating_sub(kept));
        }
        self.pending = rest.to_vec();
        due
    }

    fn recognize<'a>(
        &mut self,
        model: &'a Model,
        now: f64,
    ) -> Result<Option<WakeMatch<'a>>, ChannelError> {
        let words = self.words(model, model.boost)?;
        let found = find_wake_phrase(&words, &model.phrases, model.max_distance);
        let end = found
            .and_then(|found| words.get(found.last))
            .map_or(now, |word| word.end);
        let heard = found.map(|found| Heard {
            phrase: found.phrase.text().into(),
            complete: found.last + 1 < words.len() || now - end >= WORD_END,
        });
        let reading = self.activity.recognized(heard);
        let Some(found) = found else { return Ok(None) };
        let certain = match reading {
            Reading::Unfinished => false,
            _ if model.boost <= 0.0 => true,
            Reading::First => self
                .heard_unboosted(model, &found, end, UNBOOSTED_FIRST_DISTANCE)?
                .unwrap_or(false),
            // In a noisy room nothing may be heard without the boost: that proves nothing.
            Reading::Settled => self
                .heard_unboosted(model, &found, end, UNBOOSTED_DISTANCE)?
                .unwrap_or(true),
        };
        Ok(certain.then_some(found))
    }

    /// Whether the phrase is still there, `looser` times further, when recognition does
    /// not favor it. None if no word is heard in its place.
    fn heard_unboosted(
        &self,
        model: &Model,
        found: &WakeMatch<'_>,
        end: f64,
        looser: f64,
    ) -> Result<Option<bool>, ChannelError> {
        let mut words = self.words(model, 0.0)?;
        words.retain(|word| {
            word.end > found.start - PLACE_MARGIN && word.start < end + PLACE_MARGIN
        });
        if words.is_empty() {
            return Ok(None);
        }
        let phrase = std::slice::from_ref(found.phrase);
        let distance = model.max_distance * looser;
        Ok(Some(find_wake_phrase(&words, phrase, distance).is_some()))
    }

    fn words(&self, model: &Model, boost: f32) -> Result<Vec<HeardWord>, ChannelError> {
        let origin = self.audio.seconds() - seconds(self.recent.len() + self.pending.len());
        let mut speech = Transcription::new(&model.recognizer, "fr", DEFAULT_BEAM)?;
        if boost > 0.0 {
            let phrases: Vec<_> = model.phrases.iter().map(WakePhrase::text).collect();
            speech.set_context_phrases(&phrases, boost);
        }
        speech.push(&self.recent);
        speech.finish();
        Ok(speech
            .flatten()
            .map(|word| HeardWord {
                start: origin + f64::from(word.start),
                end: origin + f64::from(word.end),
                text: word.text,
            })
            .collect())
    }
}

/// Length of a few seconds of audio at 16 kHz.
#[expect(
    clippy::cast_precision_loss,
    reason = "the audio kept is a few thousand samples"
)]
fn seconds(samples: usize) -> f64 {
    samples as f64 / f64::from(tinyasr::SAMPLE_RATE)
}

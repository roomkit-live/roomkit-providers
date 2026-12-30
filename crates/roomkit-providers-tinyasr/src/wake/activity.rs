//! Decide when recent audio is worth recognizing, and when a phrase is certain.
use std::time::Duration;

/// Samples of one voice activity measure, 32 ms at 16 kHz.
pub(super) const BLOCK: usize = 512;
const BLOCK_MS: u128 = 32;

/// Voice begins above the first probability and lasts until the second.
const VOICE: f32 = 0.5;
const STILL_VOICE: f32 = 0.35;

// Durations below are in blocks of 32 ms.

/// No phrase is complete before this much speech.
const FIRST: u32 = 16;
/// While someone speaks, recognize this often.
const EVERY: u32 = 10;
/// On a slow machine, less often: recognition takes at most a third of the time.
const SHARE: u128 = 3;
/// Speech shorter than this is a noise.
const NOISE: u32 = 10;
/// Speech is over after this much silence.
const END: u32 = 8;
/// Read a phrase again after this long: the end of a word can change its beginning.
const AGAIN: u32 = 8;
/// After this much silence, what follows is another sentence.
const PAUSE: u32 = 26;

/// A phrase found by one recognition.
pub(super) struct Heard {
    pub(super) phrase: String,
    /// Its last word is over.
    pub(super) complete: bool,
}

/// How settled the phrase of one recognition is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reading {
    /// There is no phrase, or its last word may go on.
    Unfinished,
    /// The phrase is whole, but the speech goes on and may still change it.
    First,
    /// Speech ended, or the previous recognition found the same phrase.
    Settled,
}

/// Speech and silence of one microphone, block after block.
#[derive(Debug, Default)]
pub(super) struct Activity {
    speaking: bool,
    /// Speech since the last pause.
    speech: u32,
    /// Silence since the last speech.
    silence: u32,
    /// Audio since the last recognition.
    since: u32,
    /// The current speech holds something that was not recognized yet.
    unread: bool,
    /// The phrase of the last recognition, to be heard once more.
    candidate: Option<String>,
    /// Audio the last recognition is worth, on a slow machine.
    rest: u32,
}

impl Activity {
    /// Follow one more block. True when it is time to recognize.
    pub(super) fn hear(&mut self, voice: f32) -> bool {
        self.speaking = voice > if self.speaking { STILL_VOICE } else { VOICE };
        self.since = self.since.saturating_add(1);
        if self.speaking {
            self.silence = 0;
            self.speech = self.speech.saturating_add(1);
            self.unread = true;
        } else {
            self.silence = self.silence.saturating_add(1);
        }
        let due = if self.candidate.is_some() {
            self.since >= AGAIN
        } else if self.speaking {
            self.speech >= FIRST && self.since >= EVERY.max(self.rest)
        } else {
            self.unread && self.over() && self.speech >= NOISE
        };
        if due {
            self.since = 0;
            self.unread = self.speaking;
        }
        if self.paused() {
            self.speech = 0;
            self.unread = false;
        }
        due
    }

    /// Note how long a recognition took.
    pub(super) fn took(&mut self, time: Duration) {
        self.rest = u32::try_from(time.as_millis() * SHARE / BLOCK_MS).unwrap_or(u32::MAX);
    }

    /// Note what a recognition found, and how settled it is.
    pub(super) fn recognized(&mut self, heard: Option<Heard>) -> Reading {
        let previous = self.candidate.take();
        let Some(heard) = heard else {
            return Reading::Unfinished;
        };
        if heard.complete && (self.over() || previous.as_ref() == Some(&heard.phrase)) {
            return Reading::Settled;
        }
        self.candidate = Some(heard.phrase);
        if heard.complete {
            Reading::First
        } else {
            Reading::Unfinished
        }
    }

    /// Whether the last sentence is over and forgotten.
    pub(super) fn paused(&self) -> bool {
        self.silence >= PAUSE
    }

    fn over(&self) -> bool {
        self.silence >= END
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocks(activity: &mut Activity, voice: f32, count: u32) -> Vec<u32> {
        (1..=count).filter(|_| activity.hear(voice)).collect()
    }
    fn heard(phrase: &str, complete: bool) -> Heard {
        Heard {
            phrase: phrase.into(),
            complete,
        }
    }

    #[test]
    fn silence_costs_no_recognition() {
        let none: [u32; 0] = [];
        assert_eq!(blocks(&mut Activity::default(), 0.1, 10_000), none);
    }

    #[test]
    fn speech_is_recognized_as_it_goes_then_once_at_its_end() {
        let mut activity = Activity::default();
        assert_eq!(blocks(&mut activity, 0.9, 40), [16, 26, 36]);
        assert_eq!(blocks(&mut activity, 0.1, 200), [8]);
    }

    #[test]
    fn a_slow_machine_recognizes_less_often() {
        let mut activity = Activity::default();
        assert_eq!(blocks(&mut activity, 0.9, 16), [16]);
        activity.took(Duration::from_millis(50));
        assert_eq!(blocks(&mut activity, 0.9, 10), [10]);
        activity.took(Duration::from_millis(320));
        assert_eq!(blocks(&mut activity, 0.9, 40), [30]);
    }

    #[test]
    fn a_short_noise_is_not_speech() {
        let mut activity = Activity::default();
        let none: [u32; 0] = [];
        assert_eq!(blocks(&mut activity, 0.9, 5), none);
        assert_eq!(blocks(&mut activity, 0.1, 100), none);
        // The pause separates it from the next sentence.
        assert_eq!(blocks(&mut activity, 0.9, 16), [16]);
    }

    #[test]
    fn a_phrase_is_heard_twice_while_someone_speaks() {
        let mut activity = Activity::default();
        assert_eq!(blocks(&mut activity, 0.9, 16), [16]);
        let salut = || Some(heard("salut marcel", true));
        assert_eq!(activity.recognized(salut()), Reading::First);
        assert_eq!(blocks(&mut activity, 0.9, 8), [8]);
        assert_eq!(activity.recognized(salut()), Reading::Settled);
    }

    #[test]
    fn another_phrase_or_an_unfinished_word_starts_over() {
        let mut activity = Activity::default();
        blocks(&mut activity, 0.9, 16);
        for (found, reading) in [
            (Some(heard("salut marcel", true)), Reading::First),
            (Some(heard("hey alexa", true)), Reading::First),
            (Some(heard("hey alexa", false)), Reading::Unfinished),
            (None, Reading::Unfinished),
            (Some(heard("hey alexa", true)), Reading::First),
        ] {
            assert_eq!(activity.recognized(found), reading);
        }
    }

    #[test]
    fn once_speech_is_over_one_reading_is_enough() {
        let mut activity = Activity::default();
        blocks(&mut activity, 0.9, 16);
        blocks(&mut activity, 0.1, 8);
        let found = Some(heard("salut marcel", true));
        assert_eq!(activity.recognized(found), Reading::Settled);
    }
}

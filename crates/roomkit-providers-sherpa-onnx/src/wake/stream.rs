//! Recognizer state of one microphone.
use super::phonemes::{distance, phonemes};
use bytes::Bytes;
use roomkit::{
    ChannelError,
    voice::{AudioFrame, WakeWordDetection, pipeline::PcmRateConverter},
};
use sherpa_onnx::{OnlineRecognizer, OnlineStream};
use std::sync::Arc;

const RATE: u32 = 16_000;
/// Kroko decodes 1.28 s at a time. A second decoder half a block later halves
/// the wait for the block that completes a phrase.
const OFFSETS: [usize; 2] = [0, 10_240];
/// No wake phrase holds a silence this long, in seconds.
const PAUSE: f64 = 0.8;
/// How far back a phrase can begin, in seconds.
const WINDOW: f64 = 4.0;
const MAX_WORDS: usize = 6;

pub(super) struct Phrase {
    pub(super) text: String,
    pub(super) phonemes: Vec<char>,
}

/// The loaded model and what it listens for, shared by every stream.
pub(super) struct Model {
    pub(super) recognizer: OnlineRecognizer,
    pub(super) phrases: Vec<Phrase>,
    pub(super) hotwords: String,
    pub(super) max_distance: f64,
}

struct Lane {
    stream: OnlineStream,
    offset: f64,
    last_text: String,
}

pub(super) struct Stream {
    model: Arc<Model>,
    lanes: Vec<Lane>,
    source_rate: u32,
    rate: PcmRateConverter,
    samples: u64,
}

struct Word {
    text: String,
    start: f64,
    end: f64,
}

struct Match<'a> {
    phrase: &'a Phrase,
    distance: f64,
    start: f64,
}

impl Stream {
    pub(super) fn new(model: Arc<Model>, source_rate: u32) -> Result<Self, ChannelError> {
        let lanes = OFFSETS.map(|offset| {
            let stream = if model.hotwords.is_empty() {
                model.recognizer.create_stream()
            } else {
                model
                    .recognizer
                    .create_stream_with_hotwords(&model.hotwords)
            };
            stream.accept_waveform(RATE.cast_signed(), &vec![0.0; offset]);
            Lane {
                stream,
                offset: seconds(offset as u64),
                last_text: String::new(),
            }
        });
        Ok(Self {
            model,
            lanes: lanes.into(),
            source_rate,
            rate: PcmRateConverter::new(source_rate, RATE)?,
            samples: 0,
        })
    }

    pub(super) fn process(
        &mut self,
        frame: &AudioFrame,
    ) -> Result<Option<WakeWordDetection>, ChannelError> {
        if frame.sample_rate != self.source_rate {
            return Err("the microphone rate changed during a wake word stream".into());
        }
        let pcm = self.rate.push(mono(frame))?;
        let samples: Vec<_> = pcm
            .as_chunks::<2>()
            .0
            .iter()
            .map(|s| f32::from(i16::from_le_bytes(*s)) / 32768.0)
            .collect();
        self.samples += samples.len() as u64;
        let now = seconds(self.samples);
        for lane in &mut self.lanes {
            lane.stream.accept_waveform(RATE.cast_signed(), &samples);
            if let Some(found) = lane.decode(&self.model) {
                return Ok(Some(WakeWordDetection {
                    phrase: found.phrase.text.clone(),
                    confidence: Some(1.0 - found.distance),
                    elapsed_ms: (now - found.start).max(0.0) * 1000.0,
                }));
            }
        }
        Ok(None)
    }
}

impl Lane {
    fn decode<'a>(&mut self, model: &'a Model) -> Option<Match<'a>> {
        while model.recognizer.is_ready(&self.stream) {
            model.recognizer.decode(&self.stream);
            let found = self.read(model);
            // Days of listening must not accumulate in one transcript.
            if model.recognizer.is_endpoint(&self.stream) {
                model.recognizer.reset(&self.stream);
                self.last_text.clear();
            }
            if found.is_some() {
                return found;
            }
        }
        None
    }

    fn read<'a>(&mut self, model: &'a Model) -> Option<Match<'a>> {
        let result = model.recognizer.get_result(&self.stream)?;
        if result.text == self.last_text {
            return None;
        }
        self.last_text = result.text;
        let origin = f64::from(result.start_time.unwrap_or_default()) - self.offset;
        let words = words(&result.tokens, &result.timestamps?, origin);
        model.find(&words)
    }
}

impl Model {
    /// Compare whole words: "Alexandre" does not contain "Alexa".
    fn find(&self, words: &[Word]) -> Option<Match<'_>> {
        let mut best: Option<Match<'_>> = None;
        for first in 0..words.len() {
            for (heard, start) in runs(words.get(first..)?) {
                let sounds = phonemes(&heard);
                for phrase in &self.phrases {
                    let distance = distance(&phrase.phonemes, &sounds);
                    if distance <= self.max_distance
                        && best.as_ref().is_none_or(|b| distance < b.distance)
                    {
                        best = Some(Match {
                            phrase,
                            distance,
                            start,
                        });
                    }
                }
            }
        }
        best
    }
}

/// Growing runs of words from the first one, up to a pause, with their start.
fn runs(words: &[Word]) -> Vec<(String, f64)> {
    let mut runs = Vec::new();
    let mut text = String::new();
    let mut previous: Option<&Word> = None;
    for word in words.iter().take(MAX_WORDS) {
        if previous.is_some_and(|p| word.start - p.end > PAUSE) {
            break;
        }
        text.push_str(&word.text);
        runs.push((text.clone(), words.first().map_or(0.0, |w| w.start)));
        previous = Some(word);
    }
    runs
}

fn words(tokens: &[String], times: &[f32], origin: f64) -> Vec<Word> {
    let last = times.last().copied().map_or(0.0, f64::from);
    let mut words: Vec<Word> = Vec::new();
    for (token, &time) in tokens.iter().zip(times) {
        let time = f64::from(time);
        let begins = token.starts_with([' ', '▁']);
        let text = token.replace('▁', " ");
        match words.last_mut() {
            Some(word) if !begins => {
                word.text.push_str(&text);
                word.end = origin + time;
            }
            _ => words.push(Word {
                text,
                start: origin + time,
                end: origin + time,
            }),
        }
    }
    words.retain(|word| word.start >= origin + last - WINDOW);
    words
}

#[expect(
    clippy::cast_precision_loss,
    reason = "centuries of samples stay exact in a double"
)]
fn seconds(samples: u64) -> f64 {
    samples as f64 / f64::from(RATE)
}

fn mono(frame: &AudioFrame) -> Bytes {
    if frame.channels == 1 {
        return frame.data.clone();
    }
    frame
        .data
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|&[a, b, c, d]| {
            i16::midpoint(i16::from_le_bytes([a, b]), i16::from_le_bytes([c, d])).to_le_bytes()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn heard(tokens: &[(&str, f32)]) -> Vec<(String, f64)> {
        let (tokens, times): (Vec<_>, Vec<_>) =
            tokens.iter().map(|&(t, at)| (t.to_owned(), at)).unzip();
        runs(&words(&tokens, &times, 10.0))
    }

    #[test]
    fn pieces_join_into_words_with_the_time_of_the_first_piece() {
        assert_eq!(
            heard(&[("▁Sal", 1.0), ("ut", 1.25), ("▁Mar", 1.5), ("cel", 1.75)]),
            [(" Salut".into(), 11.0), (" Salut Marcel".into(), 11.0)]
        );
    }

    #[test]
    fn a_phrase_does_not_span_a_pause() {
        assert_eq!(
            heard(&[(" Salut", 1.0), (" Marcel", 2.5)]),
            [(" Salut".into(), 11.0)]
        );
    }

    #[test]
    fn words_older_than_the_window_are_forgotten() {
        assert_eq!(
            heard(&[(" Salut", 1.0), (" Marcel", 5.5)]),
            [(" Marcel".into(), 15.5)]
        );
    }
}

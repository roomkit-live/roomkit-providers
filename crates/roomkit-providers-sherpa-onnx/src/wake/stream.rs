//! Recognizer state of one microphone.
use roomkit::{
    ChannelError,
    voice::{AudioFrame, WakeWordDetection},
};
use roomkit_providers_speech::wake::{
    HeardWord, WAKE_WINDOW, WakeAudio, WakeMatch, WakePhrase, find_wake_phrase,
};
use sherpa_onnx::{OnlineRecognizer, OnlineStream};
use std::sync::Arc;

const RATE: u32 = 16_000;
/// Kroko decodes 1.28 s at a time. A second decoder half a block later halves
/// the wait for the block that completes a phrase. In samples and in seconds.
const OFFSETS: [(usize, f64); 2] = [(0, 0.0), (10_240, 0.64)];

/// The loaded model and what it listens for, shared by every stream.
pub(super) struct Model {
    pub(super) recognizer: OnlineRecognizer,
    pub(super) phrases: Vec<WakePhrase>,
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
    audio: WakeAudio,
}

impl Stream {
    pub(super) fn new(model: Arc<Model>, source_rate: u32) -> Result<Self, ChannelError> {
        let lanes = OFFSETS.map(|(padding, offset)| {
            let stream = if model.hotwords.is_empty() {
                model.recognizer.create_stream()
            } else {
                model
                    .recognizer
                    .create_stream_with_hotwords(&model.hotwords)
            };
            stream.accept_waveform(RATE.cast_signed(), &vec![0.0; padding]);
            Lane {
                stream,
                offset,
                last_text: String::new(),
            }
        });
        Ok(Self {
            model,
            lanes: lanes.into(),
            audio: WakeAudio::new(source_rate)?,
        })
    }

    pub(super) fn process(
        &mut self,
        frame: &AudioFrame,
    ) -> Result<Option<WakeWordDetection>, ChannelError> {
        let samples = self.audio.push(frame)?;
        let now = self.audio.seconds();
        for lane in &mut self.lanes {
            lane.stream.accept_waveform(RATE.cast_signed(), &samples);
            if let Some(found) = lane.decode(&self.model) {
                return Ok(Some(WakeWordDetection {
                    phrase: found.phrase.text().into(),
                    confidence: Some(1.0 - found.distance),
                    elapsed_ms: (now - found.start).max(0.0) * 1000.0,
                }));
            }
        }
        Ok(None)
    }
}

impl Lane {
    fn decode<'a>(&mut self, model: &'a Model) -> Option<WakeMatch<'a>> {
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

    fn read<'a>(&mut self, model: &'a Model) -> Option<WakeMatch<'a>> {
        let result = model.recognizer.get_result(&self.stream)?;
        if result.text == self.last_text {
            return None;
        }
        self.last_text = result.text;
        let origin = f64::from(result.start_time.unwrap_or_default()) - self.offset;
        let words = words(&result.tokens, &result.timestamps?, origin);
        find_wake_phrase(&words, &model.phrases, model.max_distance)
    }
}

fn words(tokens: &[String], times: &[f32], origin: f64) -> Vec<HeardWord> {
    let last = times.last().copied().map_or(0.0, f64::from);
    let mut words: Vec<HeardWord> = Vec::new();
    for (token, &time) in tokens.iter().zip(times) {
        let time = f64::from(time);
        let begins = token.starts_with([' ', '▁']);
        let text = token.replace('▁', " ");
        match words.last_mut() {
            Some(word) if !begins => {
                word.text.push_str(&text);
                word.end = origin + time;
            }
            _ => words.push(HeardWord {
                text,
                start: origin + time,
                end: origin + time,
            }),
        }
    }
    words.retain(|word| word.start >= origin + last - WAKE_WINDOW);
    words
}

#[cfg(test)]
mod tests {
    use super::*;
    fn heard(tokens: &[(&str, f32)]) -> Vec<(String, f64, f64)> {
        let (tokens, times): (Vec<_>, Vec<_>) =
            tokens.iter().map(|&(t, at)| (t.to_owned(), at)).unzip();
        words(&tokens, &times, 10.0)
            .into_iter()
            .map(|word| (word.text, word.start, word.end))
            .collect()
    }

    #[test]
    fn pieces_join_into_words_with_the_times_of_their_ends() {
        assert_eq!(
            heard(&[("▁Sal", 1.0), ("ut", 1.25), ("▁Mar", 1.5), ("cel", 1.75)]),
            [
                (" Salut".into(), 11.0, 11.25),
                (" Marcel".into(), 11.5, 11.75)
            ]
        );
    }

    #[test]
    fn words_older_than_the_window_are_forgotten() {
        assert_eq!(
            heard(&[(" Salut", 1.0), (" Marcel", 5.5)]),
            [(" Marcel".into(), 15.5, 15.5)]
        );
    }
}

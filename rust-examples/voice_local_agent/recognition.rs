//! Compare local input levels and Deepgram word times at each live endpoint.
use super::{
    input::Audio,
    input_level::{InputLevel, SoundTiming},
};
use futures_util::{StreamExt, TryStreamExt};
use roomkit::{
    ChannelError,
    voice::{SttProvider, TranscriptionResult, pipeline::DuplexTurns},
};
use std::{
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

#[derive(Default)]
pub(super) struct RecognitionTiming(Mutex<State>);

#[derive(Default)]
struct State {
    input: InputLevel,
    last_word: Option<Duration>,
    endpoint: Option<EndpointTiming>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct EndpointTiming {
    word_gap: Option<Duration>,
    sound: Option<SoundTiming>,
}

impl EndpointTiming {
    pub(super) fn report(&self) {
        if let Some(sound) = &self.sound {
            println!("Input (audio clock) | {sound}");
        } else {
            println!("Input (audio clock) | no sound detected above -40 dBFS");
        }
        if let Some(gap) = self.word_gap {
            println!(
                "Deepgram | audio fed past last word at endpoint {} ms",
                gap.as_millis()
            );
        }
    }
}

impl State {
    fn record(&mut self, result: &TranscriptionResult) {
        if result.is_final && !result.text.trim().is_empty() {
            self.last_word = result
                .words
                .last()
                .and_then(|word| Duration::try_from_secs_f64(word.get("end")?.as_f64()?).ok());
        }
        if result.is_speech_end {
            let (fed, sound) = self.input.endpoint();
            let word_gap = self.last_word.take().and_then(|end| fed.checked_sub(end));
            self.endpoint = Some(EndpointTiming { word_gap, sound });
        }
    }
}

impl RecognitionTiming {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn listen<'a>(&'a self, stt: &'a impl SttProvider, audio: Audio) -> DuplexTurns<'a> {
        let audio =
            audio.inspect_ok(|chunk| self.state().input.push(&chunk.data, chunk.sample_rate));
        let results = stt
            .transcribe_stream(audio.boxed(), None)
            .inspect_ok(|result| self.state().record(result));
        DuplexTurns::new(results.boxed())
    }

    pub(super) async fn next_turn(
        &self,
        turns: &mut DuplexTurns<'_>,
    ) -> Result<Option<(String, Option<EndpointTiming>)>, ChannelError> {
        // A queued turn may precede the latest endpoint or an echo. Only pair an
        // endpoint with a turn when DuplexTurns actually read it in this call.
        {
            let mut state = self.state();
            state.endpoint = None;
            state.input.listening();
        }
        let words = turns.next_turn().await?;
        Ok(words.map(|words| (words, self.state().endpoint.take())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::stream;

    #[tokio::test]
    async fn a_word_gap_belongs_only_to_its_live_endpoint() -> Result<(), ChannelError> {
        let timing = RecognitionTiming::default();
        timing.state().input.push(&vec![0; 2 * 2400], 1000);
        let words = TranscriptionResult {
            is_final: true,
            words: vec![serde_json::from_value(serde_json::json!({"end": 1.75}))?],
            ..TranscriptionResult::new("hello")
        };
        let boundary = TranscriptionResult {
            is_speech_end: true,
            ..TranscriptionResult::new("")
        };
        let consumed = tokio::sync::Notify::new();
        let events = [words.clone(), boundary.clone(), words, boundary];
        let stream = stream::iter(events.into_iter().enumerate())
            .map(|(i, event)| {
                timing.state().record(&event);
                if i == 3 {
                    consumed.notify_one();
                }
                Ok(event)
            })
            .boxed();
        let mut turns = DuplexTurns::new(stream);
        assert_eq!(
            timing.next_turn(&mut turns).await?,
            Some((
                "hello".into(),
                Some(EndpointTiming {
                    word_gap: Some(Duration::from_millis(650)),
                    sound: None
                })
            ))
        );
        // Consume the next endpoint during a reply. It must not be timed again
        // when the already queued turn is picked up.
        turns
            .during_reply(async {
                consumed.notified().await;
                Ok(())
            })
            .await?;
        assert_eq!(
            timing.next_turn(&mut turns).await?,
            Some(("hello".into(), None))
        );
        Ok(())
    }
}

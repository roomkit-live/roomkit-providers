//! Estimate endpointing delay on Deepgram's input audio clock.
use super::input::Audio;
use futures_util::{StreamExt, TryStreamExt};
use roomkit::{
    ChannelError,
    voice::{SttProvider, TranscriptionResult, pipeline::DuplexTurns},
};
use std::{
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

#[derive(Default)]
pub(super) struct RecognitionTiming {
    audio_ms: AtomicU64,
    endpoint_gap: Mutex<Option<Duration>>,
}

impl RecognitionTiming {
    pub(super) fn listen<'a>(&'a self, stt: &'a impl SttProvider, audio: Audio) -> DuplexTurns<'a> {
        // The recognizer requires a fixed rate; both input sources are mono PCM16.
        let mut frames = 0u64;
        let audio = audio.inspect_ok(move |chunk| {
            frames += chunk.data.len() as u64 / 2;
            self.audio_ms.store(
                frames * 1000 / u64::from(chunk.sample_rate),
                Ordering::Relaxed,
            );
        });
        let mut last_word = None;
        let results = stt
            .transcribe_stream(audio.boxed(), None)
            .inspect_ok(move |result| {
                self.record(result, &mut last_word);
            });
        DuplexTurns::new(results.boxed())
    }

    fn record(&self, result: &TranscriptionResult, last_word: &mut Option<Duration>) {
        if result.is_final && !result.text.trim().is_empty() {
            *last_word = result
                .words
                .last()
                .and_then(|word| Duration::try_from_secs_f64(word.get("end")?.as_f64()?).ok());
        }
        if result.is_speech_end {
            let fed = Duration::from_millis(self.audio_ms.load(Ordering::Relaxed));
            *self
                .endpoint_gap
                .lock()
                .unwrap_or_else(PoisonError::into_inner) =
                last_word.take().and_then(|end| fed.checked_sub(end));
        }
    }

    pub(super) async fn next_turn(
        &self,
        turns: &mut DuplexTurns<'_>,
    ) -> Result<Option<(String, Option<Duration>)>, ChannelError> {
        // A queued turn may precede the latest endpoint or an echo. Only pair an
        // endpoint with a turn when DuplexTurns actually read it in this call.
        self.take_gap();
        let words = turns.next_turn().await?;
        Ok(words.map(|words| (words, self.take_gap())))
    }

    fn take_gap(&self) -> Option<Duration> {
        self.endpoint_gap
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::stream;

    #[tokio::test]
    async fn a_word_gap_belongs_only_to_its_live_endpoint() -> Result<(), ChannelError> {
        let timing = RecognitionTiming::default();
        timing.audio_ms.store(2400, Ordering::Relaxed);
        let words = TranscriptionResult {
            is_final: true,
            words: vec![serde_json::from_value(serde_json::json!({"end": 1.75}))?],
            ..TranscriptionResult::new("hello")
        };
        let boundary = TranscriptionResult {
            is_speech_end: true,
            ..TranscriptionResult::new("")
        };
        let mut last = None;
        let consumed = tokio::sync::Notify::new();
        let events = [words.clone(), boundary.clone(), words, boundary];
        let stream = stream::iter(events.into_iter().enumerate())
            .map(|(i, event)| {
                timing.record(&event, &mut last);
                if i == 3 {
                    consumed.notify_one();
                }
                Ok(event)
            })
            .boxed();
        let mut turns = DuplexTurns::new(stream);
        assert_eq!(
            timing.next_turn(&mut turns).await?,
            Some(("hello".into(), Some(Duration::from_millis(650))))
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

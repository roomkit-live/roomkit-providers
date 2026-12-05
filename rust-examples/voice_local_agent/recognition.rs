//! Compare local input levels and Deepgram word times at each live endpoint.
use super::input_level::{InputLevel, SoundTiming};
use futures_util::stream::BoxStream;
use futures_util::{StreamExt, TryStreamExt};
use roomkit::{
    ChannelError,
    voice::{AudioChunk, SttAudio, SttProvider, TranscriptionResult, VoiceFuture},
};
use roomkit_providers_deepgram::DeepgramSttProvider;
use std::{fmt, sync::Arc};
use std::{
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

#[derive(Default)]
pub(super) struct RecognitionTiming(Mutex<State>);

#[derive(Default)]
struct State {
    input: InputLevel,
    has_words: bool,
    last_word: Option<Duration>,
    endpoint: Option<EndpointTiming>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct EndpointTiming {
    word_gap: Option<Duration>,
    sound: Option<SoundTiming>,
}

impl fmt::Display for EndpointTiming {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(sound) = &self.sound {
            writeln!(f, "Input (audio clock) | {sound}")?;
        } else {
            writeln!(f, "Input (audio clock) | no sound detected above -40 dBFS")?;
        }
        if let Some(gap) = self.word_gap {
            writeln!(
                f,
                "Deepgram | audio fed past last word at endpoint {} ms",
                gap.as_millis()
            )?;
        }
        Ok(())
    }
}

impl State {
    fn record(&mut self, result: &TranscriptionResult) {
        if (result.is_final || result.is_speech_end) && !result.text.trim().is_empty() {
            self.has_words = true;
            self.last_word = result
                .words
                .last()
                .and_then(|word| Duration::try_from_secs_f64(word.get("end")?.as_f64()?).ok());
        }
        if result.is_speech_end && std::mem::take(&mut self.has_words) {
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

    pub(super) fn starting(&self) {
        self.state().input.listening();
    }
}

pub(super) struct MeasuredStt(pub DeepgramSttProvider, pub Arc<RecognitionTiming>);

impl SttProvider for MeasuredStt {
    fn name(&self) -> &str {
        self.0.name()
    }
    fn supports_streaming(&self) -> bool {
        self.0.supports_streaming()
    }
    fn supports_speech_end(&self) -> bool {
        self.0.supports_speech_end()
    }
    fn keeps_stream_across_turns(&self) -> bool {
        self.0.keeps_stream_across_turns()
    }
    fn transcribe<'a>(
        &'a self,
        audio: SttAudio,
        language: Option<&'a str>,
    ) -> VoiceFuture<'a, TranscriptionResult> {
        self.0.transcribe(audio, language)
    }
    fn transcribe_stream<'a>(
        &'a self,
        audio: BoxStream<'a, Result<AudioChunk, ChannelError>>,
        language: Option<&'a str>,
    ) -> BoxStream<'a, Result<TranscriptionResult, ChannelError>> {
        let audio =
            audio.inspect_ok(|chunk| self.1.state().input.push(&chunk.data, chunk.sample_rate));
        self.0
            .transcribe_stream(audio.boxed(), language)
            .inspect_ok(|r| {
                let mut state = self.1.state();
                state.record(r);
                if let Some(end) = state.endpoint.take() {
                    super::endpoint_trace::input_timing(&end);
                    state.input.listening();
                }
            })
            .boxed()
    }
    fn close(&self) -> VoiceFuture<'_> {
        self.0.close()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compares_a_final_word_with_the_audio_submitted_at_its_boundary() {
        let mut state = State::default();
        state.input.push(&vec![0; 4800], 1000);
        let mut word = TranscriptionResult::new("hello");
        word.words = vec![serde_json::from_value(serde_json::json!({"end":1.75})).unwrap()];
        state.record(&word);
        state.record(&TranscriptionResult {
            is_speech_end: true,
            ..TranscriptionResult::new("")
        });
        assert_eq!(
            state.endpoint.unwrap().word_gap,
            Some(Duration::from_millis(650))
        );
    }
}

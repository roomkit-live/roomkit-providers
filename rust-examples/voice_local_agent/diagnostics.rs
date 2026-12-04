//! Observe turn timing at the recognizer, model, synthesizer and physical speaker.
use super::{recognition::RecognitionTiming, timing::ReplyTiming};
use futures_util::{StreamExt, TryStreamExt, stream::BoxStream};
use roomkit::{
    ChannelError, HookOptions, HookTrigger, RoomKit,
    model::{AudioContent, HookResult, RoomContext, hook::AllowOptions},
    voice::{AudioChunk, BargeInEvent, TranscriptionEvent, TtsContext, TtsProvider, VoiceFuture},
};
use roomkit_providers_elevenlabs::ElevenLabsTtsProvider;
use roomkit_providers_local_audio::LocalAudioBackend;
use std::{
    io::{self, Write},
    sync::{Arc, Mutex, PoisonError},
};

#[derive(Clone, Default)]
pub(super) struct Diagnostics(Arc<Mutex<Option<Arc<ReplyTiming>>>>);

impl Diagnostics {
    pub(super) fn observe(
        kit: &RoomKit,
        backend: &LocalAudioBackend,
        input: Arc<RecognitionTiming>,
    ) -> Result<Self, ChannelError> {
        let metrics = Self::default();
        let turn = metrics.clone();
        kit.hook(
            HookTrigger::OnTranscription,
            move |event: TranscriptionEvent, _: RoomContext| {
                turn.finish();
                println!("You: {}", event.text);
                turn.0
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .replace(Arc::new(ReplyTiming::new()));
                std::future::ready(HookResult::allow(AllowOptions::default()))
            },
            HookOptions::default(),
        )?;
        let cut = metrics.clone();
        kit.hook(
            HookTrigger::OnBargeIn,
            move |event: BargeInEvent, _: RoomContext| {
                println!("Interrupted after {} ms.", event.audio_position_ms);
                cut.finish();
                async {}
            },
            HookOptions {
                execution: roomkit::HookExecution::Async,
                ..Default::default()
            },
        )?;
        let speaker = metrics.clone();
        let _remove = backend.on_audio_played(Arc::new(move |_, frame| {
            if frame
                .metadata
                .get("played_bytes")
                .and_then(serde_json::Value::as_u64)
                .is_some_and(|n| n > 0)
                && let Some(t) = speaker.current()
            {
                t.rendered();
            }
            if frame
                .metadata
                .get("playback_ended")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
            {
                speaker.finish();
                input.starting();
            }
        }));
        Ok(metrics)
    }
    fn current(&self) -> Option<Arc<ReplyTiming>> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
    pub(super) fn finish(&self) {
        if let Some(t) = self.0.lock().unwrap_or_else(PoisonError::into_inner).take() {
            println!("{t}");
        }
    }
}

// Forward the original deltas unmodified, displaying them as ElevenLabs consumes them.
pub(super) struct MeasuredSpeech(pub ElevenLabsTtsProvider, pub Diagnostics);
impl TtsProvider for MeasuredSpeech {
    fn synthesize<'a>(
        &'a self,
        text: &'a str,
        voice: Option<&'a str>,
    ) -> VoiceFuture<'a, AudioContent> {
        self.0.synthesize(text, voice)
    }
    fn supports_streaming_input(&self) -> bool {
        self.0.supports_streaming_input()
    }
    fn synthesize_stream<'a>(
        &'a self,
        text: &'a str,
        voice: Option<&'a str>,
        context: Option<&'a TtsContext>,
    ) -> BoxStream<'a, Result<AudioChunk, ChannelError>> {
        self.0.synthesize_stream(text, voice, context)
    }
    fn synthesize_stream_input<'a>(
        &'a self,
        text: BoxStream<'a, Result<String, ChannelError>>,
        voice: Option<&'a str>,
        context: Option<&'a TtsContext>,
    ) -> BoxStream<'a, Result<AudioChunk, ChannelError>> {
        let timing = self.1.current();
        let mut line = Line {
            started: false,
            timing: timing.clone(),
        };
        let text = text
            .and_then(move |piece| std::future::ready(line.display(piece)))
            .boxed();
        self.0
            .synthesize_stream_input(text, voice, context)
            .inspect_ok(move |chunk| {
                if !chunk.data.is_empty()
                    && let Some(t) = &timing
                {
                    t.received_pcm();
                }
            })
            .boxed()
    }
    fn close(&self) -> VoiceFuture<'_> {
        self.0.close()
    }
}
struct Line {
    started: bool,
    timing: Option<Arc<ReplyTiming>>,
}
impl Line {
    fn display(&mut self, piece: String) -> Result<String, ChannelError> {
        if !piece.is_empty() {
            let mut out = io::stdout().lock();
            if !self.started {
                if let Some(t) = &self.timing {
                    write!(out, "[+{} ms] ", t.first_text().as_millis())?;
                }
                write!(out, "Assistant: ")?;
                self.started = true;
            }
            write!(out, "{piece}")?;
            out.flush()?;
        }
        Ok(piece)
    }
}
impl Drop for Line {
    fn drop(&mut self) {
        if self.started {
            println!();
        }
    }
}

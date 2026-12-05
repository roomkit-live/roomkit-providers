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

struct ActiveTurn {
    timing: Arc<ReplyTiming>,
    rendered_at_start: u64,
}

#[derive(Clone)]
pub(super) struct Diagnostics {
    closing: Arc<std::sync::atomic::AtomicBool>,
    turn: Arc<Mutex<Option<ActiveTurn>>>,
    fault: tokio::sync::watch::Receiver<Option<&'static str>>,
}
impl Diagnostics {
    pub(super) fn observe(
        kit: &RoomKit,
        backend: &Arc<LocalAudioBackend>,
        input: &RecognitionTiming,
    ) -> Result<Self, ChannelError> {
        use roomkit::voice::VoiceBackend;
        let (fault, failure) = tokio::sync::watch::channel(None);
        let metrics = Self {
            closing: Arc::default(),
            turn: Arc::default(),
            fault: failure,
        };
        let closing = Arc::clone(&metrics.closing);
        let disconnect = fault.clone();
        let _remove = backend.on_client_disconnected(Arc::new(move |_| {
            if !closing.load(std::sync::atomic::Ordering::Acquire) {
                disconnect.send_replace(Some("local audio disconnected"));
            }
        }));
        Self::monitor_answer(kit, fault)?;
        let begin = metrics.clone();
        let device = Arc::downgrade(backend);
        kit.hook(
            HookTrigger::OnTranscription,
            move |event: TranscriptionEvent, _: RoomContext| {
                begin.finish();
                println!("You: {}", event.text);
                let start = device
                    .upgrade()
                    .map_or(0, |b| b.rendered_samples(&event.session));
                begin
                    .turn
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .replace(ActiveTurn {
                        timing: Arc::new(ReplyTiming::new()),
                        rendered_at_start: start,
                    });
                std::future::ready(HookResult::allow(AllowOptions::default()))
            },
            HookOptions::default(),
        )?;
        kit.hook(
            HookTrigger::OnBargeIn,
            move |event: BargeInEvent, _: RoomContext| {
                println!("Interrupted after {} ms.", event.audio_position_ms);
                async {}
            },
            HookOptions {
                execution: roomkit::HookExecution::Async,
                ..Default::default()
            },
        )?;
        let speaker = metrics.clone();
        let _remove = backend.on_audio_played(Arc::new(move |_, frame| {
            let mut turn = speaker.turn.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(active) = turn.as_ref() else {
                return;
            };
            if frame
                .metadata
                .get("rendered_samples")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0)
                <= active.rendered_at_start
                || !active.timing.has_pcm()
            {
                return;
            }
            active.timing.rendered();
            if frame
                .metadata
                .get("playback_ended")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
            {
                println!("{}", active.timing);
                turn.take();
            }
        }));
        let silent = metrics.clone();
        kit.hook(
            HookTrigger::OnSpeakDecision,
            move |event: roomkit_ai::SpeakDecisionEvent, _: RoomContext| {
                if !event.late && event.decision.mode == roomkit_ai::speaking::SpeakMode::Silent {
                    silent.finish();
                }
                std::future::ready(HookResult::allow(AllowOptions::default()))
            },
            HookOptions::default(),
        )?;
        // The next listening interval starts at each completed recognizer boundary.
        input.starting();
        Ok(metrics)
    }

    pub(super) fn monitor_answer(
        kit: &RoomKit,
        fault: tokio::sync::watch::Sender<Option<&'static str>>,
    ) -> Result<(), ChannelError> {
        kit.hook(
            HookTrigger::OnAiResponse,
            move |answer: roomkit_ai::AiResponseEvent, _: RoomContext| {
                if answer.response_content.trim().is_empty()
                    && answer.loop_end_reason.as_deref() != Some("cancelled")
                {
                    fault.send_replace(Some("the assistant returned no spoken answer"));
                }
                async {}
            },
            HookOptions {
                execution: roomkit::HookExecution::Async,
                ..Default::default()
            },
        )?;
        Ok(())
    }
    pub(super) async fn failed(&self) -> Result<(), ChannelError> {
        let mut fault = self.fault.clone();
        let message = fault.wait_for(Option::is_some).await?;
        Err(message.unwrap_or("local voice session ended").into())
    }
    pub(super) fn closing(&self) {
        self.closing
            .store(true, std::sync::atomic::Ordering::Release);
    }
    pub(super) fn check(&self) -> Result<(), ChannelError> {
        self.fault
            .borrow()
            .map_or(Ok(()), |error| Err(error.into()))
    }
    fn current(&self) -> Option<Arc<ReplyTiming>> {
        self.turn
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(|active| Arc::clone(&active.timing))
    }
    pub(super) fn finish(&self) {
        if let Some(active) = self
            .turn
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            println!("{}", active.timing);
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
        let line = Line {
            started: false,
            timing: timing.clone(),
        };
        let text =
            futures_util::stream::try_unfold((text, line), |(mut text, mut line)| async move {
                let Some(piece) = text.try_next().await? else {
                    return Ok(None);
                };
                Ok(Some((line.display(piece)?, (text, line))))
            })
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
            let first = !self.started;
            if first {
                super::endpoint_trace::start_reply();
                self.started = true;
            }
            let mut out = io::stdout().lock();
            if first {
                if let Some(t) = &self.timing {
                    write!(out, "[+{} ms] ", t.first_text().as_millis())?;
                }
                write!(out, "Assistant: ")?;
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
            drop(writeln!(io::stdout().lock()));
            super::endpoint_trace::finish_reply();
        }
    }
}

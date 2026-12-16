//! Observe a single local conversation on one monotonic clock.
pub(super) mod metrics;
mod speech;
mod text;
use roomkit::{
    ChannelError, HookOptions, HookTrigger, RoomKit,
    model::{HookResult, RoomContext, hook::AllowOptions},
    voice::{
        BackchannelEvent, StreamingTtsAdapter, TranscriptionEvent, TtsProvider, VoiceBackend,
        VoiceSession,
    },
};
use roomkit_providers_local_audio::LocalAudioBackend;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{
    fmt,
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
    time::Instant,
};
use tracing_subscriber::{
    filter::{LevelFilter, Targets},
    fmt::{format::Writer, time::FormatTime},
    prelude::*,
};

const TARGET: &str = "voice_channel::latency";
struct Clock(Instant);
impl FormatTime for Clock {
    fn format_time(&self, out: &mut Writer<'_>) -> fmt::Result {
        write!(out, "Profile +{} ms |", self.0.elapsed().as_millis())
    }
}

#[derive(Clone)]
pub(super) struct Profile {
    state: Arc<Mutex<State>>,
    backend: Weak<LocalAudioBackend>,
    show_words: bool,
}
#[derive(Default)]
struct State {
    count: u64,
    streams: u64,
    handback_seen: bool,
    turn_claimed: bool,
    last_sound: Option<Instant>,
    turn: Option<Arc<Turn>>,
    speaker: Option<PendingOutput>,
}
struct Turn {
    number: u64,
    accepted: Instant,
    last_sound: Option<Instant>,
    session: Arc<VoiceSession>,
}
struct Reply {
    stream: u64,
    turn: Option<Arc<Turn>>,
    overlapping_sources: bool,
}

impl Reply {
    fn microphone_turn(&self) -> Option<&Turn> {
        self.turn.as_deref().filter(|_| !self.overlapping_sources)
    }
}

struct PendingOutput {
    stream: u64,
    background: bool,
    turn: Arc<Turn>,
    pcm: Instant,
    baseline: u64,
}

impl State {
    fn accepted(&mut self, event: TranscriptionEvent, show_words: bool) {
        self.count += 1;
        if show_words {
            tracing::debug!(target: TARGET, turn = self.count, speaker = event.sender_name.as_deref(), text = ?event.text, "STT");
        }
        let now = Instant::now();
        let last_sound = self.last_sound.take();
        tracing::debug!(target: TARGET, turn = self.count, last_mic_sound_to_room_ms = last_sound.map(|t| (now-t).as_millis()), "RoomKit accepted transcript");
        self.turn_claimed = false;
        self.turn = Some(Arc::new(Turn {
            number: self.count,
            accepted: now,
            last_sound,
            session: event.session,
        }));
        self.speaker = None;
    }

    fn reply(&mut self) -> Reply {
        self.streams += 1;
        // A hand-back shares the headset, but does not answer the latest STT turn.
        let overlapping_sources = self.handback_seen || self.turn_claimed;
        self.turn_claimed = true;
        Reply {
            stream: self.streams,
            turn: self.turn.clone(),
            overlapping_sources,
        }
    }

    fn rendered(&mut self, total: u64) -> Option<PendingOutput> {
        if total > self.speaker.as_ref()?.baseline {
            self.speaker.take()
        } else {
            None
        }
    }
}

impl Profile {
    pub(super) fn install(
        kit: &RoomKit,
        backend: &Arc<LocalAudioBackend>,
        assistant: &roomkit::model::ChannelId,
    ) -> Result<Self, ChannelError> {
        let show_words = std::env::var("VOICE_TRACE_TEXT").as_deref() == Ok("1");
        let targets = Targets::new()
            .with_target(TARGET, LevelFilter::DEBUG)
            .with_target("roomkit::voice::vad", LevelFilter::DEBUG)
            .with_target("roomkit::voice::turn", LevelFilter::DEBUG)
            .with_target("roomkit::voice::pipeline::debug_taps", LevelFilter::WARN)
            .with_target("roomkit_providers_anthropic::latency", LevelFilter::DEBUG)
            .with_target("roomkit_providers_deepgram::latency", LevelFilter::DEBUG)
            .with_target("roomkit_providers_deepgram::endpoint", LevelFilter::DEBUG)
            .with_target("roomkit_providers_sherpa_onnx::latency", LevelFilter::DEBUG)
            .with_target("roomkit_providers_gradium::latency", LevelFilter::DEBUG)
            .with_target("roomkit_providers_local_audio::latency", LevelFilter::DEBUG);
        // Use the event text only when requested. Otherwise keep the core's anonymous marker.
        let targets = if show_words {
            targets
        } else {
            targets.with_target("roomkit::voice::backchannel", LevelFilter::DEBUG)
        };
        tracing_subscriber::registry()
            .with(targets)
            .with(
                tracing_subscriber::fmt::layer()
                    .with_timer(Clock(Instant::now()))
                    .with_target(false)
                    .with_level(false)
                    .with_ansi(false),
            )
            .try_init()?;
        let profile = Self {
            state: Arc::default(),
            backend: Arc::downgrade(backend),
            show_words,
        };
        if std::env::var_os("VOICE_REASONING_MODEL").is_some()
            || std::env::var_os("VOICE_REASONING_PROVIDER").is_some()
        {
            profile.watch_generations(kit, assistant)?;
        }
        if show_words {
            Self::watch_backchannel_text(kit)?;
        }
        profile.microphone(backend);
        profile.speaker(backend);
        let caller = profile.clone();
        kit.hook(
            HookTrigger::OnTranscription,
            move |event: TranscriptionEvent, _: RoomContext| {
                caller.state().accepted(event, caller.show_words);
                std::future::ready(HookResult::allow(AllowOptions::default()))
            },
            HookOptions::default(),
        )?;
        Ok(profile)
    }

    fn watch_backchannel_text(kit: &RoomKit) -> Result<(), ChannelError> {
        kit.hook(
            HookTrigger::OnBackchannel,
            |event: BackchannelEvent, _: RoomContext| async move {
                tracing::debug!(target: TARGET, text = ?event.text, "Backchannel acknowledged");
            },
            HookOptions {
                execution: roomkit::HookExecution::Async,
                ..Default::default()
            },
        )?;
        Ok(())
    }

    fn watch_generations(
        &self,
        kit: &RoomKit,
        assistant: &roomkit::model::ChannelId,
    ) -> Result<(), ChannelError> {
        let profile = self.clone();
        kit.hook(
            HookTrigger::BeforeAiGeneration,
            move |event: roomkit_ai::AiGenerationEvent, _: RoomContext| {
                if let Some(turn) = event.trigger {
                    let result = turn
                        .metadata
                        .get("runtime_record")
                        .and_then(serde_json::Value::as_str)
                        == Some("handback");
                    if result {
                        // TTS doesn't receive the trigger. After this point a queued
                        // result can share the speaker with a new caller turn.
                        profile.state().handback_seen = true;
                    }
                    let source = if result { "task result" } else { "caller" };
                    tracing::debug!(target: TARGET, source, event=%turn.id,
                        generation=roomkit::current_turn_id().as_deref(),
                        task=turn.metadata.get("task_id").and_then(serde_json::Value::as_str),
                        "Voice model generation started");
                }
                std::future::ready(HookResult::allow(AllowOptions::default()))
            },
            HookOptions {
                channel_ids: Some([assistant.clone()].into()),
                priority: 250,
                ..Default::default()
            },
        )?;
        Ok(())
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn microphone(&self, backend: &LocalAudioBackend) {
        let mic = self.clone();
        let first = AtomicBool::new(true);
        let _remove = backend.on_audio_received(Arc::new(move |_, data| {
            if first.swap(false, Ordering::Relaxed) {
                tracing::debug!(target: TARGET, "First microphone block delivered");
            }
            // Post-AEC mono PCM16. A loud block can include residual echo or noise.
            let samples = data.as_chunks::<2>().0;
            if !samples.is_empty() {
                let energy: u64 = samples
                    .iter()
                    .map(|&b| u64::from(i16::from_le_bytes(b).unsigned_abs()).pow(2))
                    .sum();
                if energy >= 328 * 328 * samples.len() as u64 {
                    mic.state().last_sound = Some(Instant::now());
                }
            }
            Box::pin(std::future::ready(Ok(())))
        }));
    }

    fn first_pcm(&self, reply: &Reply, started: Instant, provider: &str) {
        let pcm = Instant::now();
        let stream = reply.stream;
        let number = reply.microphone_turn().map(|t| t.number);
        tracing::debug!(target: TARGET, provider, stream, turn=number, tts_to_pcm_ms = (pcm - started).as_millis(), "First reply PCM");
        let Some(turn) = reply.turn.as_ref() else {
            return;
        };
        let Some(device) = self.backend.upgrade() else {
            return;
        };
        let baseline = device.rendered_samples(&turn.session);
        let mut state = self.state();
        if state.streams == stream && (reply.overlapping_sources || state.count == turn.number) {
            state.speaker = Some(PendingOutput {
                stream,
                background: reply.overlapping_sources,
                turn: Arc::clone(turn),
                pcm,
                baseline,
            });
        }
    }

    fn speaker(&self, backend: &LocalAudioBackend) {
        let observer = self.clone();
        let first = AtomicBool::new(true);
        let _remove = backend.on_audio_played(Arc::new(move |_, frame| {
            let Some(total) = frame
                .metadata
                .get("rendered_samples")
                .and_then(serde_json::Value::as_u64)
            else {
                return;
            };
            if total > 0 && first.swap(false, Ordering::Relaxed) {
                tracing::debug!(target: TARGET, "First session output observed");
            }
            let played = observer.state().rendered(total);
            if let Some(played) = played {
                played.report();
            }
        }));
    }
    pub(super) fn speech(
        profile: Option<&Self>,
        tts: Arc<dyn TtsProvider>,
    ) -> Result<Arc<dyn TtsProvider>, ChannelError> {
        let Some(profile) = profile else {
            return Ok(tts);
        };
        // Observe one reply around the adapter. Measuring individual sentence
        // calls would classify them as greetings and reset the latency clock.
        let input: Arc<dyn TtsProvider> =
            if !tts.supports_streaming_input() && tts.supports_sentence_synthesis() {
                Arc::new(StreamingTtsAdapter::new(tts)?)
            } else {
                tts
            };
        Ok(Arc::new(speech::Measured(input, profile.clone())))
    }
}

impl PendingOutput {
    fn report(&self) {
        let now = Instant::now();
        tracing::debug!(target: TARGET,
            stream = self.stream, turn = (!self.background).then_some(self.turn.number),
            pcm_to_output_ms = (now - self.pcm).as_millis(),
            room_to_output_ms = (!self.background).then(|| (now - self.turn.accepted).as_millis()),
            last_mic_sound_to_output_ms = self.turn.last_sound.filter(|_| !self.background).map(|t| (now - t).as_millis()),
            "First reply output observed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use roomkit::{
        model::{ChannelId, ParticipantId, RoomId},
        voice::{TranscriptionEventOptions, VoiceSessionOptions},
    };
    #[test]
    fn the_profiler_measures_the_adapted_reply_as_one_stream() -> Result<(), ChannelError> {
        use roomkit_providers_phonon::{PhononTtsConfig, PhononTtsProvider};

        let profile = Profile {
            state: Arc::default(),
            backend: Weak::new(),
            show_words: false,
        };
        let tts: Arc<dyn TtsProvider> = Arc::new(PhononTtsProvider::new(PhononTtsConfig::new(
            "./unused", "fr",
        ))?);
        let plain = Profile::speech(None, Arc::clone(&tts))?;
        assert!(Arc::ptr_eq(&plain, &tts));
        assert!(plain.supports_sentence_synthesis());
        let measured = Profile::speech(Some(&profile), tts)?;
        assert!(measured.supports_streaming_input());
        assert_eq!(measured.name(), plain.name());
        Ok(())
    }

    fn speech() -> Result<TranscriptionEvent, ChannelError> {
        let session = Arc::new(VoiceSession::new(
            "headset".into(),
            RoomId::new("room")?,
            ParticipantId::new("caller")?,
            ChannelId::new("voice")?,
            VoiceSessionOptions::default(),
        ));
        Ok(TranscriptionEvent::new(
            session,
            "hello".into(),
            TranscriptionEventOptions::default(),
        ))
    }
    #[test]
    fn background_outputs_have_separate_streams_on_the_same_headset() -> Result<(), ChannelError> {
        let mut state = State::default();
        state.accepted(speech()?, false);
        let first = state.reply();
        assert_eq!(first.microphone_turn().unwrap().number, 1);
        state.accepted(speech()?, false);
        state.handback_seen = true;
        let second = state.reply();
        let third = state.reply();
        assert_ne!(second.stream, third.stream);
        assert!(second.microphone_turn().is_none());
        assert!(third.microphone_turn().is_none());
        assert!(Arc::ptr_eq(&second.turn.unwrap(), &third.turn.unwrap()));
        Ok(())
    }

    #[test]
    fn the_greeting_and_late_device_callbacks_do_not_count_as_the_reply() -> Result<(), ChannelError>
    {
        let mut state = State {
            last_sound: Some(Instant::now()),
            ..State::default()
        };
        state.accepted(speech()?, false);
        let turn = state.turn.take().unwrap();
        assert!(turn.last_sound.is_some());
        assert!(state.rendered(800).is_none());
        state.speaker = Some(PendingOutput {
            stream: 1,
            background: false,
            turn,
            pcm: Instant::now(),
            baseline: 800,
        });
        assert!(state.rendered(650).is_none());
        assert!(state.rendered(800).is_none());
        assert_eq!(state.rendered(801).unwrap().turn.number, 1);
        assert!(state.rendered(1000).is_none());
        state.accepted(speech()?, false);
        assert!(state.turn.as_ref().unwrap().last_sound.is_none());
        assert_eq!(state.count, 2);
        Ok(())
    }
}

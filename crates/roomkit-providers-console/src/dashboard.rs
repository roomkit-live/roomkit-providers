//! An observer with a bounded transcript. No microphone, decoder or TTS dependency.

mod state;
use crate::terminal::{Mode, Terminal, interactive, next_event, quit};
use crossterm::{
    cursor::MoveTo,
    event::{Event, KeyCode, KeyEventKind},
    queue,
    terminal::{self, Clear, ClearType},
};
use roomkit::{
    ConversationStore, HookExecution, HookPayload, HookRegistration, HookTrigger, RoomKit,
    RoomKitError, SessionStartedEvent, ToolCallEvent,
    model::{RoomContext, RoomId},
    voice::{
        AudioLevelEvent, BargeInEvent, PartialTranscriptionEvent, SpeechBoundary,
        TranscriptionEvent, TtsText, VadAudioLevelEvent,
        transcription::{RealtimeTranscriptionEvent, TranscriptionRole},
    },
};
use state::State;
use std::{
    io::{self, Write},
    sync::{Arc, Mutex},
    time::Duration,
};

/// Live voice dashboard. Owns only its observer registrations, removed on
/// drop. Create one per room to keep conversations separate.
pub struct RoomKitConsole<S: ConversationStore> {
    kit: RoomKit<S>,
    room: RoomId,
    created_at: roomkit::model::Timestamp,
    state: Arc<Mutex<State>>,
    hooks: Vec<(HookTrigger, String)>,
}

impl<S: ConversationStore> Drop for RoomKitConsole<S> {
    fn drop(&mut self) {
        for (trigger, name) in self.hooks.drain(..) {
            self.kit.hooks_for(trigger).remove_global_hook(&name);
        }
    }
}

impl<S: ConversationStore> RoomKitConsole<S> {
    /// Observe a room without changing routing or interrupting playback.
    ///
    /// # Errors
    /// If registration fails, remove the observers already attached.
    pub async fn new(kit: &RoomKit<S>, room: RoomId) -> Result<Self, RoomKitError> {
        let mut board = Self {
            kit: kit.clone(),
            created_at: kit
                .get_room(&room, roomkit::GetRoomOptions::default())
                .await?
                .created_at,
            room,
            state: Arc::default(),
            hooks: Vec::new(),
        };
        board.observe(
            HookTrigger::OnSessionStarted,
            |s, e: SessionStartedEvent| {
                if let Some(session) = e.session {
                    s.start(
                        &session,
                        e.timestamp,
                        e.channel_id.as_str(),
                        &e.participant_id,
                    );
                }
            },
        )?;
        board.watch_audio()?;
        board.watch_transcripts()?;
        board.watch_output()?;
        Ok(board)
    }

    fn watch_audio(&mut self) -> Result<(), RoomKitError> {
        self.observe(
            HookTrigger::OnInputAudioLevel,
            |s, e: AudioLevelEvent<true>| {
                if s.accepts(&e.session) {
                    s.input = e.level_db;
                }
            },
        )?;
        self.observe(
            HookTrigger::OnOutputAudioLevel,
            |s, e: AudioLevelEvent<false>| {
                if s.accepts(&e.session) {
                    s.output = e.level_db;
                }
            },
        )?;
        self.observe(HookTrigger::OnVadAudioLevel, |s, e: VadAudioLevelEvent| {
            if !s.accepts(&e.session) {
                return;
            }
            s.input = e.level_db;
            s.speech = e.is_speech;
        })?;
        self.observe(HookTrigger::OnSpeechStart, |s, e: SpeechBoundary<true>| {
            if s.accepts(&e.0) {
                s.listen();
            }
        })?;
        self.observe(HookTrigger::OnSpeechEnd, |s, e: SpeechBoundary<false>| {
            if s.accepts(&e.0) {
                s.status = "Processing";
            }
        })?;
        Ok(())
    }

    fn watch_transcripts(&mut self) -> Result<(), RoomKitError> {
        self.observe(
            HookTrigger::OnPartialTranscription,
            |s, e: PartialTranscriptionEvent| {
                if s.accepts(&e.session) {
                    s.partial(e.role == "assistant", &e.text);
                }
            },
        )?;
        self.observe(HookTrigger::OnTranscription, |s, e: TranscriptionEvent| {
            if s.accepts(&e.session) {
                s.record(false, &e.text);
            }
        })?;
        self.observe(
            HookTrigger::OnTranscription,
            |s, e: RealtimeTranscriptionEvent| {
                if !s.accepts(&e.session) {
                    return;
                }
                let assistant = e.role == TranscriptionRole::Assistant;
                if e.is_final {
                    s.record(assistant, &e.text);
                } else {
                    s.partial(assistant, &e.text);
                }
            },
        )?;
        Ok(())
    }

    fn watch_output(&mut self) -> Result<(), RoomKitError> {
        self.observe(HookTrigger::BeforeTts, |s, e: TtsText<true>| {
            s.record(true, &e.0);
            s.status = "Speaking";
        })?;
        self.observe(HookTrigger::AfterTts, |s, _: TtsText<false>| {
            s.status = "Idle";
        })?;
        self.observe(HookTrigger::OnBargeIn, |s, e: BargeInEvent| {
            if !s.accepts(&e.session) {
                return;
            }
            s.status = "Listening";
            s.interruptions += 1;
        })?;
        self.observe(HookTrigger::OnToolCall, |s, e: ToolCallEvent| {
            if e.session.as_ref().is_none_or(|session| s.accepts(session)) {
                s.tool(&e);
            }
        })?;
        Ok(())
    }

    fn observe<P: HookPayload>(
        &mut self,
        trigger: HookTrigger,
        apply: fn(&mut State, P),
    ) -> Result<(), RoomKitError> {
        let room = self.room.clone();
        let created_at = self.created_at;
        let state = Arc::clone(&self.state);
        let mut registration = HookRegistration::new(
            trigger,
            HookExecution::Async,
            move |event: P, ctx: RoomContext| {
                if ctx.room.id == room && ctx.room.created_at == created_at {
                    apply(
                        &mut state
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner),
                        event,
                    );
                }
                async {}
            },
        );
        registration.priority = 999;
        let registered = self.kit.hooks_for(trigger).register(registration)?;
        self.hooks.push((trigger, registered.name));
        Ok(())
    }

    /// Plain text for a custom display. No escape sequences or tool arguments.
    #[must_use]
    pub fn snapshot(&self, columns: u16, rows: u16) -> String {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .render(self.room.as_str(), columns, rows)
    }

    /// Display the dashboard until Q, Escape, Ctrl-C or Ctrl-D. Dropping
    /// the future leaves the alternate screen.
    ///
    /// # Errors
    /// Returns an I/O error if a terminal cannot be acquired or refreshed.
    pub async fn run(&self) -> io::Result<()> {
        if !interactive() {
            return Err(io::Error::other("voice dashboard requires a terminal"));
        }
        let _terminal = Terminal::enter(Mode::Dashboard)?;
        let mut ticks = tokio::time::interval(Duration::from_millis(80));
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut previous = String::new();
        loop {
            ticks.tick().await;
            for _ in 0..64 {
                let Some(event) = next_event()? else {
                    break;
                };
                if let Event::Key(key) = event
                    && key.kind != KeyEventKind::Release
                    && (quit(key) || matches!(key.code, KeyCode::Esc | KeyCode::Char('q')))
                {
                    return Ok(());
                }
            }
            let (cols, rows) = terminal::size()?;
            let text = self.snapshot(cols.saturating_sub(1), rows);
            if text != previous {
                let mut out = io::stdout().lock();
                queue!(out, MoveTo(0, 0), Clear(ClearType::All))?;
                out.write_all(text.replace('\n', "\r\n").as_bytes())?;
                out.flush()?;
                previous = text;
            }
        }
    }
}

impl<S: ConversationStore> std::fmt::Debug for RoomKitConsole<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RoomKitConsole")
            .field("observers", &self.hooks.len())
            .finish_non_exhaustive()
    }
}

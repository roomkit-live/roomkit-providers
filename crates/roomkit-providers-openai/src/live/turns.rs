//! Independent quiet periods for the two speakers of a duplex conversation.
use super::callbacks::Event;
use roomkit_realtime::TranscriptionRole;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tokio::time::Instant;

#[derive(Default)]
struct Turn {
    deadline: Option<Instant>,
    text: String,
}

pub(super) struct Turns {
    user: Turn,
    assistant: Turn,
    gap: Duration,
}
impl Turns {
    pub(super) fn new(gap: Duration) -> Self {
        Self {
            user: Turn::default(),
            assistant: Turn::default(),
            gap,
        }
    }
    pub(super) fn deadline(&self) -> Option<Instant> {
        [self.user.deadline, self.assistant.deadline]
            .into_iter()
            .flatten()
            .min()
    }
    fn turn(&mut self, role: TranscriptionRole) -> &mut Turn {
        match role {
            TranscriptionRole::User => &mut self.user,
            TranscriptionRole::Assistant => &mut self.assistant,
        }
    }
    pub(super) fn feed(
        &mut self,
        responding: &AtomicBool,
        role: TranscriptionRole,
        text: &str,
    ) -> Vec<Event> {
        let deadline = Instant::now() + self.gap;
        let turn = self.turn(role);
        let opened = turn.deadline.replace(deadline).is_none();
        turn.text.push_str(text);
        let mut events = Vec::new();
        if opened {
            if role == TranscriptionRole::Assistant {
                responding.store(true, Ordering::Release);
            }
            events.push(Event::Boundary(role, true));
        }
        if !text.is_empty() {
            events.push(Event::Transcript(role, text.to_owned(), false));
        }
        events
    }
    pub(super) fn finish(&mut self, responding: &AtomicBool, all: bool) -> Vec<Event> {
        let mut events = Vec::new();
        for role in [TranscriptionRole::User, TranscriptionRole::Assistant] {
            let turn = self.turn(role);
            if turn.deadline.is_some_and(|d| all || d <= Instant::now()) {
                let text = std::mem::take(&mut turn.text);
                turn.deadline = None;
                if !text.trim().is_empty() {
                    events.push(Event::Transcript(role, text.trim().to_owned(), true));
                }
                if role == TranscriptionRole::Assistant {
                    responding.store(false, Ordering::Release);
                }
                events.push(Event::Boundary(role, false));
            }
        }
        events
    }
}

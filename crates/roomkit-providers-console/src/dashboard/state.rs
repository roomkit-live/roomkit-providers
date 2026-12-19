use crate::terminal::{clip, single_line, tail};
use roomkit::{ToolCallEvent, model::Timestamp, voice::VoiceSession};
use std::{
    collections::VecDeque,
    sync::{Arc, Weak},
};

pub(super) struct State {
    session: String,
    identity: Option<(Weak<VoiceSession>, Timestamp)>,
    pub input: f64,
    pub output: f64,
    pub speech: bool,
    pub status: &'static str,
    pub tts: u64,
    pub interruptions: u64,
    tools: u64,
    caller: String,
    assistant: String,
    history: VecDeque<String>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            session: String::new(),
            identity: None,
            input: -60.0,
            output: -60.0,
            speech: false,
            status: "Idle",
            tts: 0,
            interruptions: 0,
            tools: 0,
            caller: String::new(),
            assistant: String::new(),
            history: VecDeque::new(),
        }
    }
}

fn bounded(text: &str) -> String {
    single_line(&text.chars().take(2048).collect::<String>())
}

fn meter(db: f64) -> String {
    let bar: String = (1..=30)
        .map(|i| {
            if db >= f64::from(i * 2 - 60) {
                '█'
            } else {
                '·'
            }
        })
        .collect();
    format!("{bar} {db:5.1} dB")
}

impl State {
    pub(super) fn accepts(&self, session: &Arc<VoiceSession>) -> bool {
        self.identity
            .as_ref()
            .is_none_or(|(current, _)| current.ptr_eq(&Arc::downgrade(session)))
    }

    pub(super) fn listen(&mut self) {
        self.caller.clear();
        self.assistant.clear();
        self.status = "Listening";
    }

    pub(super) fn start(
        &mut self,
        session: &Arc<VoiceSession>,
        started: Timestamp,
        channel: &str,
        participant: &str,
    ) {
        if self
            .identity
            .as_ref()
            .is_some_and(|(current, t)| *t > started || current.ptr_eq(&Arc::downgrade(session)))
        {
            return;
        }
        *self = Self::default();
        self.identity = Some((Arc::downgrade(session), started));
        self.session = format!(
            "{}  ·  {}  ·  {}",
            bounded(channel),
            bounded(participant),
            bounded(&session.id)
        );
    }

    pub(super) fn partial(&mut self, assistant: bool, text: &str) {
        self.status = if assistant { "Speaking" } else { "Listening" };
        let buffer = if assistant {
            &mut self.assistant
        } else {
            &mut self.caller
        };
        buffer.push_str(&bounded(text));
        if let Some((index, _)) = buffer.char_indices().rev().nth(2047) {
            buffer.drain(..index);
        }
    }

    pub(super) fn record(&mut self, assistant: bool, text: &str) {
        let label = if assistant {
            self.tts += 1;
            self.assistant.clear();
            self.status = "Idle";
            "Agent"
        } else {
            self.caller.clear();
            self.status = "Processing";
            "You"
        };
        if !text.trim().is_empty() {
            self.push(format!("{label}  {}", bounded(text)));
        }
    }

    pub(super) fn tool(&mut self, event: &ToolCallEvent) {
        self.tools += 1;
        let status = if event.cancelled {
            "cancelled"
        } else if event.refused {
            "refused"
        } else if event.is_error {
            "failed"
        } else {
            "done"
        };
        self.push(format!("Tool  {}  ·  {status}", bounded(&event.name)));
    }

    fn push(&mut self, line: String) {
        if self.history.len() == 100 {
            self.history.pop_front();
        }
        self.history.push_back(line);
    }

    pub(super) fn render(&self, room: &str, columns: u16, rows: u16) -> String {
        let width = usize::from(columns);
        let height = usize::from(rows);
        let mut lines = vec![
            format!(
                "RoomKit   VOICE   │   {}   │   {}   │   Q to quit",
                bounded(room),
                self.status
            ),
            self.session.clone(),
            format!(
                " Input  {}  {}",
                meter(self.input),
                if self.speech { "Speech" } else { "" }
            ),
            format!("Output  {}", meter(self.output)),
            format!(
                "TTS {}   │   Interruptions {}   │   Tools {}",
                self.tts, self.interruptions, self.tools
            ),
            "─".repeat(width),
        ];
        let mut live = Vec::new();
        for (label, text) in [("You", &self.caller), ("Agent", &self.assistant)] {
            if !text.is_empty() {
                live.push(format!(
                    "{label}… {}",
                    tail(text, width.saturating_sub(label.len() + 2))
                ));
            }
        }
        let available = height.saturating_sub(lines.len() + live.len());
        lines.extend(self.history.iter().rev().take(available).rev().cloned());
        lines.extend(live);
        lines
            .iter()
            .take(height)
            .map(|line| clip(line, width))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use roomkit::model::{ChannelId, ChannelType};
    #[test]
    fn a_final_replaces_the_partial_and_the_next_session_starts_empty() {
        let mut s = State::default();
        s.partial(false, "a");
        s.partial(false, "b");
        assert!(s.render("room", 70, 12).contains("You… ab"));
        s.record(false, "final");
        let view = s.render("room", 70, 12);
        assert!(!view.contains("You…"));
        assert!(view.contains("You  final"));
        let call = |id: &str, created| {
            Arc::new(VoiceSession::new(
                id.to_owned(),
                roomkit::model::RoomId::new("room").unwrap(),
                roomkit::model::ParticipantId::new("user").unwrap(),
                ChannelId::new("voice").unwrap(),
                roomkit::voice::VoiceSessionOptions {
                    created_at: Some(Timestamp::from_unix_millis(created).unwrap()),
                    ..roomkit::voice::VoiceSessionOptions::default()
                },
            ))
        };
        let next = call("same", 1);
        let previous = call("same", 2);
        let reused = call("same", 1);
        let first = Timestamp::from_unix_millis(3).unwrap();
        s.start(&previous, first, "voice", "user");
        s.record(false, "previous");
        s.start(
            &next,
            Timestamp::from_unix_millis(4).unwrap(),
            "voice",
            "user",
        );
        s.start(&previous, first, "voice", "user");
        assert!(!s.render("room", 70, 12).contains("previous"));
        assert!(!s.accepts(&reused));
        assert!(!s.accepts(&previous));
        assert!(s.accepts(&next));
        assert!(!s.render("room", 70, 12).contains("final"));
    }

    #[test]
    fn a_refusal_or_cancellation_is_not_a_success() {
        let mut s = State::default();
        let mut tool = ToolCallEvent::new(
            ChannelId::new("ai").unwrap(),
            ChannelType::AI,
            "id",
            "search",
            roomkit::model::Metadata::default(),
        );
        tool.is_error = true;
        tool.refused = true;
        s.tool(&tool);
        tool.cancelled = true;
        s.tool(&tool);
        let view = s.render("room", 70, 12);
        assert!(view.contains("refused"));
        assert!(view.contains("cancelled"));
        assert!(!view.contains("done"));
    }
}

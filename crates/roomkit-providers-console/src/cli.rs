//! Keyboard and prompt lifecycle. The channel still owns message routing.

use crate::{
    display::Display,
    telemetry::{Agent, Subscription},
    terminal::{Mode, Terminal, interactive, next_event, quit, single_line},
};
use crossterm::{
    event::{Event, KeyCode, KeyEventKind, KeyModifiers},
    terminal,
};
use roomkit::{
    ChannelError, CliChannel, CliChannelOptions, CliRenderer, CliRunOptions, ConversationStore,
    RoomKit, model::RoomId,
};
use std::{
    collections::VecDeque,
    io,
    panic::AssertUnwindSafe,
    sync::{Arc, Mutex},
    time::Duration,
};

/// Terminal for one CLI channel. Enable `console` for an interactive prompt
/// and `markdown` for formatted replies. Both options default to false.
pub struct CliConsole {
    channel: CliChannel,
    display: Arc<Display>,
}

impl CliConsole {
    /// Create the channel and its display without touching terminal modes.
    #[must_use]
    pub fn new(mut options: CliChannelOptions) -> Self {
        if options.console {
            options.markdown = true;
            if options.prompt == "You: " {
                options.prompt = "❯ ".into();
            }
            if options.user_color == "\x1b[33m" {
                options.user_color = "\x1b[38;2;99;102;241m".into();
            }
        }
        let display = Arc::new(Display::new(options.clone()));
        Self {
            channel: CliChannel::with_renderer(options, Arc::<Display>::clone(&display)),
            display,
        }
    }

    /// Register this clone with the kit and attach it to the target room.
    #[must_use]
    pub fn channel(&self) -> CliChannel {
        self.channel.clone()
    }

    /// Read until quit or EOF. Pipes and terminals without console mode use
    /// the channel's sequential input loop. Escape drops only the active turn.
    ///
    /// # Errors
    /// Returns a terminal or inbound processing error.
    pub async fn run<S: ConversationStore>(
        &self,
        kit: &RoomKit<S>,
        room: &RoomId,
        mut options: CliRunOptions,
    ) -> Result<(), ChannelError> {
        if self.display.options.console {
            let banner = format!("RoomKit  ·  {}", single_line(room.as_str()));
            options.welcome = Some(match options.welcome {
                Some(text) => format!("{banner}\n{text}"),
                None => banner,
            });
        }
        if !self.display.options.console || !interactive() {
            return self.channel.run(kit, room, options).await;
        }
        let mut editor = Editor::default();
        let subscription = Subscription::attach(kit, room, Arc::clone(&editor.agent)).await?;
        let result = self.interact(kit, room, &options, &mut editor).await;
        subscription.finish().await;
        result
    }

    async fn interact<S: ConversationStore>(
        &self,
        kit: &RoomKit<S>,
        room: &RoomId,
        options: &CliRunOptions,
        editor: &mut Editor,
    ) -> Result<(), ChannelError> {
        let _terminal = Terminal::enter(Mode::Prompt)?;
        let _prompt = Active(&self.display);
        if let Some(welcome) = &options.welcome {
            self.display.write(&format!("{welcome}\n"))?;
        }
        let mut ticks = tokio::time::interval(Duration::from_millis(33));
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let prepare = |line: &str| self.channel.submit_line(kit, room, options, line);
        loop {
            let Some(mut submit) = editor.queue.pop_front() else {
                ticks.tick().await;
                if editor.poll(&self.display, options, prepare, false)? == Action::Quit {
                    return Ok(());
                }
                continue;
            };
            loop {
                tokio::select! {
                    result = &mut submit => {
                        match result {
                            Ok(true) => {}
                            Ok(false) => return Ok(()),
                            Err(_) => self.display.write("Could not send the message.\n")?,
                        }
                        break;
                    }
                    _ = ticks.tick() => match editor.poll(&self.display, options, prepare, true)? {
                        Action::Quit => return Ok(()),
                        Action::Cancel => break,
                        Action::Continue => {}
                    }
                }
            }
        }
    }
}

struct Active<'a>(&'a Display);
impl Drop for Active<'_> {
    fn drop(&mut self) {
        self.0.deactivate();
    }
}

type Submission = std::pin::Pin<Box<dyn Future<Output = Result<bool, ChannelError>> + Send>>;

#[derive(Default)]
struct Editor {
    agent: Arc<Mutex<Agent>>,
    input: String,
    queue: VecDeque<Submission>,
}

#[derive(PartialEq, Eq)]
enum Action {
    Quit,
    Cancel,
    Continue,
}

impl Editor {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "ignore unsupported terminal input and key combinations"
    )]
    fn poll(
        &mut self,
        display: &Display,
        options: &CliRunOptions,
        prepare: impl Fn(&str) -> Submission,
        busy: bool,
    ) -> io::Result<Action> {
        // Bound each batch so continuous input cannot starve the current turn.
        for _ in 0..64 {
            let Some(event) = next_event()? else {
                break;
            };
            match event {
                Event::Paste(text) => self.input.push_str(&single_line(&text)),
                Event::Key(key) if key.kind != KeyEventKind::Release => match key.code {
                    _ if quit(key) => return Ok(Action::Quit),
                    KeyCode::Esc if busy => return Ok(Action::Cancel),
                    KeyCode::Enter => {
                        let line = std::mem::take(&mut self.input);
                        if matches!(
                            line.trim().to_ascii_lowercase().as_str(),
                            "q" | "quit" | "exit"
                        ) {
                            return Ok(Action::Quit);
                        }
                        if !line.trim().is_empty() {
                            display.echo(&line)?;
                            self.queue.push_back(prepare(&line));
                        }
                    }
                    KeyCode::Backspace => {
                        self.input.pop();
                    }
                    KeyCode::Char(c)
                        if !key.modifiers.contains(KeyModifiers::CONTROL) && !c.is_control() =>
                    {
                        self.input.push(c);
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        let status = self.status(options, busy);
        display.refresh(terminal::size()?.0, &self.input, &status)?;
        Ok(Action::Continue)
    }

    fn status(&self, options: &CliRunOptions, busy: bool) -> String {
        let mut parts = vec!["RoomKit".to_owned()];
        let model = self
            .agent
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .label();
        if !model.is_empty() {
            parts.push(model);
        }
        if let Some(extra) = options
            .status_extra
            .as_ref()
            .and_then(|f| {
                std::panic::catch_unwind(AssertUnwindSafe(|| f()))
                    .ok()
                    .flatten()
            })
            .filter(|s| !s.is_empty())
        {
            parts.push(extra);
        }
        parts.push(
            if busy {
                "Working · Esc to cancel"
            } else {
                "Idle"
            }
            .into(),
        );
        if !self.queue.is_empty() {
            parts.push(format!("{} queued", self.queue.len()));
        }
        parts.join("  │  ")
    }
}

impl std::fmt::Debug for CliConsole {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CliConsole")
            .field("channel", &self.channel)
            .finish_non_exhaustive()
    }
}

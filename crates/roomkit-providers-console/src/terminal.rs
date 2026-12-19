//! One raw terminal owner per process. Restore even when a future is dropped.

use crossterm::{
    cursor::{Hide, Show},
    event::{
        self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEvent, KeyModifiers,
    },
    execute,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};
use std::{
    io::{self, IsTerminal},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use unicode_width::UnicodeWidthChar;

static ACTIVE: AtomicBool = AtomicBool::new(false);

pub(crate) fn interactive() -> bool {
    io::stdout().is_terminal() && io::stdin().is_terminal()
}

pub(crate) enum Mode {
    Prompt,
    Dashboard,
}

pub(crate) struct Terminal {
    mode: Mode,
    raw: bool,
}

impl Terminal {
    pub(crate) fn enter(mode: Mode) -> io::Result<Self> {
        if ACTIVE.swap(true, Ordering::AcqRel) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "another RoomKit console is running",
            ));
        }
        let mut guard = Self { mode, raw: false };
        if terminal::is_raw_mode_enabled()? {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "the terminal is already in raw mode",
            ));
        }
        terminal::enable_raw_mode()?;
        guard.raw = true;
        match guard.mode {
            Mode::Prompt => execute!(io::stdout(), EnableBracketedPaste)?,
            Mode::Dashboard => execute!(io::stdout(), EnterAlternateScreen, Hide)?,
        }
        Ok(guard)
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        if self.raw {
            let _result = match self.mode {
                Mode::Prompt => execute!(io::stdout(), DisableBracketedPaste),
                Mode::Dashboard => execute!(io::stdout(), Show, LeaveAlternateScreen),
            };
            let _result = terminal::disable_raw_mode();
        }
        ACTIVE.store(false, Ordering::Release);
    }
}

pub(crate) fn next_event() -> io::Result<Option<Event>> {
    event::poll(Duration::ZERO)?.then(event::read).transpose()
}

pub(crate) fn quit(key: KeyEvent) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('c' | 'd'))
}

pub(crate) fn single_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

pub(crate) fn clip(text: &str, mut cells: usize) -> &str {
    for (index, c) in text.char_indices() {
        let Some(rest) = cells.checked_sub(c.width().unwrap_or(0)) else {
            return text.split_at(index).0;
        };
        cells = rest;
    }
    text
}

pub(crate) fn tail(text: &str, mut cells: usize) -> &str {
    for (index, c) in text.char_indices().rev() {
        let Some(rest) = cells.checked_sub(c.width().unwrap_or(0)) else {
            return text.split_at(index + c.len_utf8()).1;
        };
        cells = rest;
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clipping_uses_screen_cells() {
        assert_eq!(clip("é界abc", 2), "é");
        assert_eq!(tail("é界abc", 5), "界abc");
        assert_eq!(tail("é界abc", 4), "abc");
    }
}

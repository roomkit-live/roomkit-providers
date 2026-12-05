//! Keep optional console text readable alongside timestamped audio events.

/// Groups only the diagnostic copy. The synthesizer still receives each delta immediately.
pub(super) struct ReplyText<F: FnMut(&str)> {
    pending: String,
    emit: F,
}

impl<F: FnMut(&str)> ReplyText<F> {
    pub(super) fn new(emit: F) -> Self {
        Self {
            pending: String::new(),
            emit,
        }
    }

    pub(super) fn push(&mut self, delta: &str) {
        for ch in delta.chars() {
            self.pending.push(ch);
            if matches!(ch, '.' | '?' | '!' | '\n') || self.pending.len() >= 160 {
                self.flush();
            }
        }
    }

    fn flush(&mut self) {
        if !self.pending.is_empty() {
            (self.emit)(&self.pending);
            self.pending.clear();
        }
    }
}

impl<F: FnMut(&str)> Drop for ReplyText<F> {
    fn drop(&mut self) {
        self.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::ReplyText;

    #[test]
    fn the_console_preserves_streamed_text_even_on_interruption() {
        let mut lines = Vec::new();
        let long = "é".repeat(100);
        {
            let mut trace = ReplyText::new(|line: &str| lines.push(line.to_owned()));
            for delta in ["Hello", "!", " Unfinished ", &long, " fragment"] {
                trace.push(delta);
            }
        }
        assert_eq!(lines.first().unwrap(), "Hello!");
        assert_eq!(lines.concat(), format!("Hello! Unfinished {long} fragment"));
        assert!(lines.len() >= 3);
    }
}

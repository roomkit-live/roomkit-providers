//! Only hold the output lock for a single draw, never across a turn.
use crate::{
    markdown::{paint, render},
    terminal::{clip, single_line, tail},
};
use crossterm::{
    cursor::{MoveToColumn, MoveUp},
    queue,
    terminal::{Clear, ClearType},
};
use roomkit::{CliChannelOptions, CliRenderer, CliStreamRenderer};
use std::{
    io::{self, IsTerminal, Write},
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
};
use unicode_width::UnicodeWidthStr;

#[derive(Default)]
struct Prompt {
    pub columns: usize,
    pub input: String,
    pub status: String,
    preview: String,
    owner: Option<u64>,
    dirty: bool,
}

struct Output {
    writer: Box<dyn Write + Send>,
    prompt: Option<Prompt>,
}

impl Output {
    fn erase(&mut self) -> io::Result<()> {
        queue!(
            self.writer,
            MoveToColumn(0),
            MoveUp(1),
            Clear(ClearType::FromCursorDown)
        )
    }

    fn draw(&mut self, options: &CliChannelOptions, color: bool) -> io::Result<()> {
        if let Some(p) = &self.prompt {
            let prompt = single_line(&options.prompt);
            let prefix = clip(&prompt, p.columns);
            let input = tail(&p.input, p.columns.saturating_sub(prefix.width()));
            let label = paint(color, &options.user_color, prefix);
            let status = paint(color, "\x1b[2m", clip(&p.status, p.columns));
            let preview = tail(&p.preview, p.columns);
            write!(self.writer, "{preview}\r\n{label}{input}\r\n{status}")?;
            let col = u16::try_from(prefix.width() + input.width()).unwrap_or(u16::MAX);
            queue!(self.writer, MoveUp(1), MoveToColumn(col))?;
        }
        self.writer.flush()
    }
}

pub(crate) struct Display {
    pub options: CliChannelOptions,
    color: bool,
    output: Mutex<Output>,
}

impl Display {
    pub(crate) fn new(options: CliChannelOptions) -> Self {
        Self {
            color: options
                .use_color
                .unwrap_or_else(|| io::stdout().is_terminal()),
            options,
            output: Mutex::new(Output {
                writer: Box::new(io::stdout()),
                prompt: None,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Output> {
        self.output
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn refresh(&self, columns: u16, input: &str, status: &str) -> io::Result<()> {
        let mut out = self.lock();
        let columns = usize::from(columns.saturating_sub(1));
        let status = single_line(status);
        if let Some(p) = &out.prompt {
            if !p.dirty && p.columns == columns && p.status == status && p.input == input {
                return Ok(());
            }
            out.erase()?;
        }
        let prompt = out.prompt.get_or_insert_with(Prompt::default);
        prompt.columns = columns;
        prompt.dirty = false;
        prompt.status = status;
        input.clone_into(&mut prompt.input);
        out.draw(&self.options, self.color)
    }

    pub(crate) fn deactivate(&self) {
        let mut out = self.lock();
        if out.prompt.take().is_some() {
            let _result = out.erase();
            let _result = out.writer.flush();
        }
    }

    pub(crate) fn echo(&self, line: &str) -> io::Result<()> {
        let label = paint(
            self.color,
            &self.options.user_color,
            &single_line(&self.options.prompt),
        );
        self.write(&format!("{label}{line}\n"))
    }

    fn label(&self, label: &str) -> String {
        paint(self.color, &self.options.agent_color, &format!("{label}:"))
    }

    fn preview(&self, id: u64, label: &str, text: Option<&str>) {
        if let Some(p) = &mut self.lock().prompt {
            if let Some(text) = text {
                let prefix = single_line(clip(label, p.columns / 3));
                let body = single_line(tail(text, p.columns.saturating_sub(prefix.width() + 2)));
                p.preview = format!("{prefix}: {body}");
                p.owner = Some(id);
            } else if p.owner == Some(id) {
                p.owner = None;
                p.preview.clear();
            } else {
                return;
            }
            p.dirty = true;
        }
    }
}

impl CliRenderer for Display {
    fn write(&self, text: &str) -> io::Result<()> {
        let mut out = self.lock();
        if out.prompt.is_some() {
            out.erase()?;
            out.writer
                .write_all(text.replace('\n', "\r\n").as_bytes())?;
            if !text.ends_with('\n') {
                out.writer.write_all(b"\r\n")?;
            }
        } else {
            out.writer.write_all(text.as_bytes())?;
        }
        out.draw(&self.options, self.color)
    }

    fn message(&self, label: &str, text: &str) -> io::Result<()> {
        let body = if self.options.markdown {
            render(text, self.color)
        } else {
            text.to_owned()
        };
        self.write(&format!("\n{} {body}\n\n", self.label(label)))
    }

    fn stream(&self, label: &str) -> io::Result<Box<dyn CliStreamRenderer + '_>> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Ok(Box::new(Reply {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            display: self,
            label: label.to_owned(),
            buffered: self.options.markdown || self.lock().prompt.is_some(),
            started: false,
            body: String::new(),
            thought: String::new(),
        }))
    }
}

struct Reply<'a> {
    id: u64,
    display: &'a Display,
    label: String,
    buffered: bool,
    started: bool,
    body: String,
    thought: String,
}

impl Reply<'_> {
    fn end_thought(&mut self) -> io::Result<()> {
        if self.thought.is_empty() {
            return Ok(());
        }
        let thought = std::mem::take(&mut self.thought);
        self.display.preview(self.id, &self.label, None);
        let block = format!("💭 {}\n", thought.trim());
        self.display.write(&paint(
            self.display.color,
            &self.display.options.thinking_color,
            &block,
        ))
    }

    fn flush(&mut self) -> io::Result<()> {
        self.end_thought()?;
        if self.started {
            self.started = false;
            if self.buffered {
                self.display.preview(self.id, &self.label, None);
                self.display
                    .message(&self.label, &std::mem::take(&mut self.body))?;
            } else {
                self.display.write("\n\n")?;
            }
        }
        Ok(())
    }
}

impl Drop for Reply<'_> {
    fn drop(&mut self) {
        // Keep the words already received when a stream is cut.
        let _result = self.flush();
        self.display.preview(self.id, &self.label, None);
    }
}

impl CliStreamRenderer for Reply<'_> {
    fn text(&mut self, delta: &str) -> io::Result<()> {
        self.end_thought()?;
        if !self.started && !self.buffered {
            self.display
                .write(&format!("\n{} ", self.display.label(&self.label)))?;
        }
        self.started = true;
        if self.buffered {
            self.body.push_str(delta);
            if delta.contains('\n')
                && let Some(end) = crate::markdown::boundary(&self.body)
            {
                let rest = self.body.split_off(end);
                self.flush()?;
                self.body = rest;
                self.started = !self.body.is_empty();
            }
            if self.started {
                self.display.preview(self.id, &self.label, Some(&self.body));
            }
            Ok(())
        } else {
            self.display.write(delta)
        }
    }
    fn activity(&mut self, line: &str) -> io::Result<()> {
        self.flush()?;
        self.display
            .preview(self.id, &self.label, Some(line.trim()));
        self.display.write(line)
    }
    fn thinking(&mut self, delta: &str) -> io::Result<()> {
        if self.started {
            self.flush()?;
        }
        self.thought.push_str(delta);
        self.display.preview(self.id, "💭", Some(&self.thought));
        Ok(())
    }
    fn finish(mut self: Box<Self>) -> io::Result<()> {
        self.flush()
    }
}

#[cfg(test)]
mod tests;

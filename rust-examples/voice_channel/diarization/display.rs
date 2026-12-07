//! Provisional captions belong to the terminal. The room supplies the attributed final.
use roomkit::{
    ChannelError, HookExecution, HookOptions, HookTrigger, RoomKit,
    model::{EventContent, RoomContext, RoomEvent},
    voice::{PartialTranscriptionEvent, SpeechBoundary},
};
use std::{
    io::{self, IsTerminal, Write},
    time::Instant,
};
use unicode_width::UnicodeWidthChar;

#[derive(Clone, Copy)]
enum Output {
    Terminal,
    Profile(Instant),
    Finals,
}

pub(super) struct Display(Output);

// Move a persistent overlap marker onto the current live-caption line.
#[cfg(all(feature = "nemotron", feature = "sherpa-onnx"))]
pub(super) fn transcript_writer() -> io::Stdout {
    if io::stderr().is_terminal() {
        Output::Terminal.clear();
    }
    io::stdout()
}

impl Drop for Display {
    fn drop(&mut self) {
        self.0.clear();
    }
}

impl Output {
    fn clear(self) {
        if matches!(self, Self::Terminal) {
            let mut screen = io::stderr().lock();
            let _written = write!(screen, "\r\x1b[2K").and_then(|()| screen.flush());
        }
    }

    fn partial(self, text: &str) {
        // Transcripts are cumulative and can contain line breaks. Keep the live
        // caption on one line even when a single speaker takes a long turn.
        let mut screen = io::stderr().lock();
        match self {
            Self::Terminal => {
                let cols = terminal_size::terminal_size_of(io::stderr())
                    .map_or(80, |(cols, _)| usize::from(cols.0));
                if cols < 5 {
                    return;
                }
                let tail = caption_tail(text, (cols - 4).min(80));
                let _written = write!(screen, "\r\x1b[2K… {tail}").and_then(|()| screen.flush());
            }
            Self::Profile(since) => {
                let _written = writeln!(
                    screen,
                    "Profile +{} ms | Partial: {text:?}",
                    since.elapsed().as_millis()
                );
            }
            Self::Finals => {}
        }
    }
    fn mark(self, stage: &str) {
        if let Self::Profile(since) = self {
            let _written = writeln!(
                io::stderr().lock(),
                "Profile +{} ms | {stage}",
                since.elapsed().as_millis()
            );
        }
    }
}

// Reserve room for the prefix and the last terminal column (automatic wrap).
fn caption_tail(text: &str, columns: usize) -> String {
    let clean = text.replace(char::is_control, " ");
    let mut remaining = columns;
    let mut start = clean.len();
    for (index, c) in clean.char_indices().rev() {
        let Some(left) = remaining.checked_sub(c.width_cjk().unwrap_or(0)) else {
            break;
        };
        remaining = left;
        start = index;
    }
    clean.get(start..).unwrap_or_default().to_owned()
}

pub(super) fn attach(kit: &RoomKit, profile: bool) -> Result<Display, ChannelError> {
    let output = if profile {
        Output::Profile(Instant::now())
    } else if io::stderr().is_terminal() {
        Output::Terminal
    } else {
        Output::Finals
    };
    let hook = HookOptions {
        execution: HookExecution::Async,
        ..Default::default()
    };
    if profile {
        kit.hook(
            HookTrigger::OnSpeechStart,
            move |_: SpeechBoundary<true>, _: RoomContext| {
                output.mark("Speech start received");
                async {}
            },
            hook.clone(),
        )?;
    }
    if !matches!(output, Output::Finals) {
        kit.hook(
            HookTrigger::OnPartialTranscription,
            move |event: PartialTranscriptionEvent, _: RoomContext| {
                output.partial(&event.text);
                async {}
            },
            hook.clone(),
        )?;
    }
    kit.hook(
        HookTrigger::AfterBroadcast,
        move |event: RoomEvent, _: RoomContext| {
            if let EventContent::Text(text) = event.content {
                output.clear();
                output.mark("Attributed turn in room");
                let name = event
                    .metadata
                    .get("sender_name")
                    .and_then(|s| s.as_str())
                    .unwrap_or("Unknown speaker");
                println!("{name}: {}", text.body);
            }
            async {}
        },
        hook,
    )?;
    Ok(Display(output))
}

#[cfg(test)]
mod tests {
    use super::caption_tail;

    #[test]
    fn a_caption_fits_narrow_terminals_and_keeps_whole_characters() {
        assert_eq!(caption_tail("0123456789", 3), "789");
        assert_eq!(caption_tail("甲乙丙", 4), "乙丙");
        assert_eq!(caption_tail("a\nb", 3), "a b");
    }
}

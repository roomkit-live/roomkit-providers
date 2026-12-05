//! Print recognizer signals and input timings between streamed assistant replies.
use std::{
    io::{self, Write},
    sync::{LazyLock, Mutex, PoisonError},
};
use tracing_subscriber::{
    filter::{LevelFilter, Targets},
    fmt::{self, MakeWriter},
    prelude::*,
};

type Console = TraceOutput<io::Stdout, io::Stderr>;
static OUTPUT: LazyLock<Mutex<Console>> =
    LazyLock::new(|| Mutex::new(TraceOutput::new(io::stdout(), io::stderr())));

pub(super) fn input_timing(end: &super::recognition::EndpointTiming) {
    let text = end.to_string();
    drop(
        OUTPUT
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .emit(Destination::Input, text.as_bytes()),
    );
}

pub(super) fn install() -> Result<(), roomkit::ChannelError> {
    tracing_subscriber::registry()
        .with(
            Targets::new().with_target("roomkit_providers_deepgram::endpoint", LevelFilter::DEBUG),
        )
        .with(
            fmt::layer()
                .with_writer(|| OUTPUT.make_writer())
                .without_time()
                .with_target(false)
                .with_level(false),
        )
        .try_init()?;
    Ok(())
}

pub(super) fn start_reply() {
    OUTPUT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .open_replies += 1;
}

pub(super) fn finish_reply() {
    // Diagnostic output is best effort, including when a reply is cancelled.
    drop(
        OUTPUT
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .finish_reply(),
    );
}

#[derive(Clone, Copy)]
enum Destination {
    Input,
    Trace,
}

struct TraceOutput<O, E> {
    stdout: O,
    stderr: E,
    open_replies: usize,
    pending: Vec<(Destination, Vec<u8>)>,
}

impl<O: Write, E: Write> TraceOutput<O, E> {
    fn new(stdout: O, stderr: E) -> Self {
        Self {
            stdout,
            stderr,
            open_replies: 0,
            pending: Vec::new(),
        }
    }

    fn emit(&mut self, to: Destination, bytes: &[u8]) -> io::Result<()> {
        if self.open_replies == 0 {
            self.print(to, bytes)
        } else {
            self.pending.push((to, bytes.to_vec()));
            Ok(())
        }
    }

    fn print(&mut self, to: Destination, bytes: &[u8]) -> io::Result<()> {
        match to {
            Destination::Input => self.stdout.write_all(bytes),
            Destination::Trace => self.stderr.write_all(bytes),
        }
    }

    fn finish_reply(&mut self) -> io::Result<()> {
        self.open_replies -= 1;
        if self.open_replies == 0 {
            for (to, bytes) in std::mem::take(&mut self.pending) {
                self.print(to, &bytes)?;
            }
        }
        Ok(())
    }
}

impl<O: Write, E: Write> Write for TraceOutput<O, E> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.emit(Destination::Trace, bytes)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stderr.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traces_remain_in_order_without_splitting_streamed_replies() -> io::Result<()> {
        let mut trace = TraceOutput::new(Vec::new(), Vec::new());
        trace.write_all(b"before\n")?;
        trace.open_replies += 1;
        trace.write_all(b"speech_final\n")?;
        trace.emit(Destination::Input, b"timing\n")?;
        trace.flush()?;
        assert_eq!(trace.stdout, b"");
        assert_eq!(trace.stderr, b"before\n");
        trace.open_replies += 1;
        trace.write_all(b"UtteranceEnd\n")?;
        trace.finish_reply()?;
        assert_eq!(trace.stderr, b"before\n");
        trace.finish_reply()?;
        trace.write_all(b"after\n")?;
        assert_eq!(trace.stdout, b"timing\n");
        assert_eq!(trace.stderr, b"before\nspeech_final\nUtteranceEnd\nafter\n");
        Ok(())
    }
}

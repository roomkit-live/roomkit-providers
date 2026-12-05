//! Keep recognizer diagnostics on stderr between streamed assistant replies.
use std::{
    io::{self, Write},
    sync::{LazyLock, Mutex, PoisonError},
};
use tracing_subscriber::{
    filter::{LevelFilter, Targets},
    fmt::{self, MakeWriter},
    prelude::*,
};

static OUTPUT: LazyLock<Mutex<TraceOutput<io::Stderr>>> =
    LazyLock::new(|| Mutex::new(TraceOutput::new(io::stderr())));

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

struct TraceOutput<W> {
    sink: W,
    open_replies: usize,
    pending: Vec<u8>,
}

impl<W: Write> TraceOutput<W> {
    fn new(sink: W) -> Self {
        Self {
            sink,
            open_replies: 0,
            pending: Vec::new(),
        }
    }

    fn finish_reply(&mut self) -> io::Result<()> {
        self.open_replies -= 1;
        if self.open_replies == 0 {
            let result = self.sink.write_all(&self.pending);
            self.pending.clear();
            result?;
            self.sink.flush()?;
        }
        Ok(())
    }
}

impl<W: Write> Write for TraceOutput<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.open_replies == 0 {
            self.sink.write(bytes)
        } else {
            self.pending.write(bytes)
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.sink.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traces_remain_in_order_without_splitting_streamed_replies() -> io::Result<()> {
        let mut trace = TraceOutput::new(Vec::new());
        trace.write_all(b"before\n")?;
        trace.open_replies += 1;
        trace.write_all(b"speech_final\n")?;
        trace.flush()?;
        assert_eq!(trace.sink, b"before\n");
        trace.open_replies += 1;
        trace.write_all(b"UtteranceEnd\n")?;
        trace.finish_reply()?;
        assert_eq!(trace.sink, b"before\n");
        trace.finish_reply()?;
        trace.write_all(b"after\n")?;
        assert_eq!(trace.sink, b"before\nspeech_final\nUtteranceEnd\nafter\n");
        Ok(())
    }
}

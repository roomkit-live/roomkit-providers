//! Per-reply wall-clock measurements shared by room delivery and playback.
use std::{fmt, sync::OnceLock, time::Duration};
use tokio::time::Instant;

pub(super) struct ReplyTiming {
    ready: Instant,
    text: OnceLock<Instant>,
    pcm: OnceLock<Instant>,
    speaker: OnceLock<Instant>,
}

impl ReplyTiming {
    pub(super) fn new() -> Self {
        Self {
            ready: Instant::now(),
            text: OnceLock::new(),
            pcm: OnceLock::new(),
            speaker: OnceLock::new(),
        }
    }

    pub(super) fn first_text(&self) -> Duration {
        *self.text.get_or_init(Instant::now) - self.ready
    }

    pub(super) fn received_pcm(&self) {
        self.pcm.get_or_init(Instant::now);
    }

    pub(super) fn has_pcm(&self) -> bool {
        self.pcm.get().is_some()
    }
    pub(super) fn rendered(&self) {
        self.speaker.get_or_init(Instant::now);
    }
}

impl fmt::Display for ReplyTiming {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fn span(from: Option<&Instant>, to: Option<&Instant>) -> String {
            from.zip(to).map_or_else(
                || "n/a".into(),
                |(from, to)| format!("{} ms", (*to - *from).as_millis()),
            )
        }
        let text = self.text.get();
        let pcm = self.pcm.get();
        let speaker = self.speaker.get();
        write!(
            f,
            "Timing | turn ready -> model text {} | text -> ElevenLabs PCM {} | PCM -> speaker {} | turn ready -> speaker {}",
            span(Some(&self.ready), text),
            span(text, pcm),
            span(pcm, speaker),
            span(Some(&self.ready), speaker)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_each_stage_and_the_total_in_milliseconds() {
        let t = ReplyTiming::new();
        for (field, ms) in [(&t.text, 420), (&t.pcm, 675), (&t.speaker, 705)] {
            field.set(t.ready + Duration::from_millis(ms)).unwrap();
        }
        t.first_text();
        t.received_pcm();
        t.rendered();
        assert_eq!(
            t.to_string(),
            "Timing | turn ready -> model text 420 ms | text -> ElevenLabs PCM 255 ms | PCM -> speaker 30 ms | turn ready -> speaker 705 ms"
        );
    }
}

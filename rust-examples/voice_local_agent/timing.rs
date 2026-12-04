//! Per-reply wall-clock measurements shared by room delivery and playback.
use std::{fmt, future::Future, sync::OnceLock, time::Duration};
use tokio::{sync::Notify, time::Instant};

pub(super) struct ReplyTiming {
    ready: Instant,
    text: OnceLock<Instant>,
    pcm: OnceLock<Instant>,
    speaker: OnceLock<Instant>,
    pcm_ready: Notify,
}

impl ReplyTiming {
    pub(super) fn new() -> Self {
        Self {
            ready: Instant::now(),
            text: OnceLock::new(),
            pcm: OnceLock::new(),
            speaker: OnceLock::new(),
            pcm_ready: Notify::new(),
        }
    }

    pub(super) fn first_text(&self) -> Duration {
        *self.text.get_or_init(Instant::now) - self.ready
    }

    pub(super) fn received_pcm(&self) {
        self.pcm.get_or_init(|| {
            self.pcm_ready.notify_one();
            Instant::now()
        });
    }

    pub(super) fn rendered(&self) {
        self.speaker.get_or_init(Instant::now);
    }

    pub(super) async fn observe_speaker<T>(
        &self,
        playback: impl Future<Output = T>,
        has_rendered: impl Fn() -> bool,
    ) -> T {
        let first_render = async {
            self.pcm_ready.notified().await;
            while !has_rendered() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            self.rendered();
        };
        tokio::pin!(playback);
        tokio::select! {
            () = first_render => playback.await,
            result = &mut playback => {
                if has_rendered() {
                    self.rendered();
                }
                result
            }
        }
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
            "Timing | turn ready -> Claude text {} | text -> ElevenLabs PCM {} | PCM -> speaker {} | turn ready -> speaker {}",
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
            "Timing | turn ready -> Claude text 420 ms | text -> ElevenLabs PCM 255 ms | PCM -> speaker 30 ms | turn ready -> speaker 705 ms"
        );
    }

    #[tokio::test]
    async fn an_empty_or_unplayed_response_does_not_create_a_speaker_time() {
        let t = ReplyTiming::new();
        t.observe_speaker(std::future::ready(()), || false).await;
        assert_eq!(t.to_string().matches("n/a").count(), 4);
        t.received_pcm();
        t.observe_speaker(std::future::ready(()), || false).await;
        assert!(t.speaker.get().is_none());
    }

    #[tokio::test]
    async fn observes_first_render_while_playback_is_still_running() {
        let t = ReplyTiming::new();
        t.received_pcm();
        let playing = t.observe_speaker(std::future::pending::<()>(), || true);
        let mut playing = std::pin::pin!(playing);
        assert!(futures_util::poll!(&mut playing).is_pending());
        assert!(t.speaker.get().is_some());
    }
}

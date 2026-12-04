//! Keep finalized segments until the STT provider detects a pause.
use futures_util::{TryStreamExt, stream::BoxStream};
use roomkit::{ChannelError, voice::TranscriptionResult};

pub(super) async fn listen(
    mut results: BoxStream<'_, Result<TranscriptionResult, ChannelError>>,
) -> Result<Option<String>, ChannelError> {
    let mut segments = Vec::new();
    while let Some(result) = results.try_next().await? {
        let text = result.text.trim();
        if result.is_final && !text.is_empty() {
            segments.push(text.to_owned());
        }
        if result.is_speech_end && !segments.is_empty() {
            return Ok(Some(segments.join(" ")));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{StreamExt, stream};
    fn result(text: &str, final_words: bool, speech_end: bool) -> TranscriptionResult {
        TranscriptionResult {
            is_final: final_words,
            is_speech_end: speech_end,
            ..TranscriptionResult::new(text)
        }
    }

    #[tokio::test]
    async fn one_pause_completes_one_turn_across_segments() -> Result<(), ChannelError> {
        let events = [
            result("", true, true),
            result("I ma", false, false),
            result("My name", true, false),
            result("is Ada.", true, false),
            result("", true, true),
        ];
        assert_eq!(
            listen(stream::iter(events.map(Ok)).boxed())
                .await?
                .as_deref(),
            Some("My name is Ada.")
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_boundary_does_not_commit_interim_words() -> Result<(), ChannelError> {
        let events = [
            result("my order", true, false),
            result("cancelled", false, true),
        ];
        assert_eq!(
            listen(stream::iter(events.map(Ok)).boxed())
                .await?
                .as_deref(),
            Some("my order")
        );
        let events = [result("one", true, false), result("two", true, true)];
        assert_eq!(
            listen(stream::iter(events.map(Ok)).boxed())
                .await?
                .as_deref(),
            Some("one two")
        );
        assert!(
            listen(stream::iter([Ok(result("unfinished", true, false))]).boxed())
                .await?
                .is_none()
        );
        Ok(())
    }
}

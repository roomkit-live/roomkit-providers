//! Decode each audio delta as soon as the SSE event is complete.
use super::{GeminiTTSProvider, LABEL, Result, audio};
use futures_util::{StreamExt, TryStreamExt, stream};
use roomkit::{ChannelError, voice::AudioChunk};
use roomkit_providers_http::sse::Events;
use roomkit_providers_speech::{Audio, synthesis::failure};
use serde_json::Value;
use std::collections::VecDeque;

pub(super) fn open<'a>(
    provider: &'a GeminiTTSProvider,
    text: &'a str,
    voice: Option<&'a str>,
) -> Audio<'a> {
    stream::once(async move {
        let response = if text.trim().is_empty() {
            None
        } else {
            Some(provider.single(text, voice, true).await?)
        };
        let reader = Reader {
            response,
            events: Events::bounded(128 * 1024 * 1024, 8 * 1024 * 1024, 8 * 1024 * 1024),
            queue: VecDeque::new(),
            failed: false,
            rate: audio::RATE,
            channels: 1,
        };
        Ok::<_, ChannelError>(stream::try_unfold(Some(reader), |state| async move {
            match state {
                Some(reader) => reader.next().await,
                None => Ok(None),
            }
        }))
    })
    .try_flatten()
    .boxed()
}
struct Reader {
    response: Option<reqwest::Response>,
    events: Events,
    queue: VecDeque<String>,
    failed: bool,
    rate: u32,
    channels: u16,
}
impl Reader {
    async fn next(mut self) -> Result<Option<(AudioChunk, Option<Self>)>> {
        loop {
            if let Some(event) = self.queue.pop_front() {
                if event == "[DONE]" {
                    self.response = None;
                    self.queue.clear();
                    continue;
                }
                let event: Value =
                    serde_json::from_str(&event).map_err(|_| "invalid Gemini event")?;
                if event.get("error").is_some_and(|e| !e.is_null())
                    || event.get("event_type").and_then(Value::as_str) == Some("error")
                {
                    return Err(failure(LABEL, None, false));
                }
                let Some(delta) = event.get("delta") else {
                    continue;
                };
                if delta["type"] != "audio" || delta["data"].is_null() || delta["data"] == "" {
                    continue;
                }
                let chunk = audio::pcm(delta, audio::bytes(delta)?, self.rate, self.channels)?;
                self.rate = chunk.sample_rate;
                self.channels = chunk.channels;
                return Ok(Some((chunk, Some(self))));
            }
            if self.failed {
                return Err("Gemini event exceeds the stream budget".into());
            }
            let Some(response) = &mut self.response else {
                let mut end = AudioChunk::new(Vec::new().into());
                end.sample_rate = self.rate;
                end.channels = self.channels;
                end.is_final = true;
                return Ok(Some((end, None)));
            };
            if let Some(bytes) = response
                .chunk()
                .await
                .map_err(|_| failure(LABEL, None, true))?
            {
                let (events, error) = self.events.feed(&bytes);
                self.queue.extend(events);
                self.failed = error.is_some();
            } else {
                self.queue
                    .extend(self.events.finish().map_err(|_| "invalid Gemini event")?);
                self.response = None;
            }
        }
    }
}

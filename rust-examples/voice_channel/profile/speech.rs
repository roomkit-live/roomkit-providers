//! Observe the first PCM before the local speaker receives the stream.
use super::{Profile, Reply, TARGET, text::ReplyText};
use futures_util::{StreamExt, TryStreamExt, stream::BoxStream};
use roomkit::{
    ChannelError,
    model::AudioContent,
    voice::{AudioChunk, TtsContext, TtsContextLevel, TtsProvider, VoiceFuture},
};
use std::{sync::Arc, time::Instant};

pub(super) struct Measured(pub(super) Arc<dyn TtsProvider>, pub(super) Profile);
impl TtsProvider for Measured {
    fn name(&self) -> &str {
        self.0.name()
    }
    fn default_voice(&self) -> Option<&str> {
        self.0.default_voice()
    }
    fn context_level(&self) -> TtsContextLevel {
        self.0.context_level()
    }
    fn release_context(&self, context_id: &str) {
        self.0.release_context(context_id);
    }
    fn warmup(&self) -> VoiceFuture<'_> {
        self.0.warmup()
    }
    fn synthesize<'a>(
        &'a self,
        text: &'a str,
        voice: Option<&'a str>,
    ) -> VoiceFuture<'a, AudioContent> {
        self.0.synthesize(text, voice)
    }
    fn supports_streaming_input(&self) -> bool {
        self.0.supports_streaming_input()
    }
    fn synthesize_stream<'a>(
        &'a self,
        text: &'a str,
        voice: Option<&'a str>,
        context: Option<&'a TtsContext>,
    ) -> BoxStream<'a, Result<AudioChunk, ChannelError>> {
        let mut first = true;
        let start = Instant::now();
        tracing::debug!(target: TARGET, provider = self.name(), "Greeting synthesis started");
        self.0.synthesize_stream(text, voice, context)
            .inspect_ok(move |chunk| {
                if first && !chunk.data.is_empty() {
                    first = false;
                    tracing::debug!(target: TARGET, tts_to_pcm_ms = start.elapsed().as_millis(), "Greeting first PCM");
                }
            })
            .boxed()
    }

    fn synthesize_stream_input<'a>(
        &'a self,
        text: BoxStream<'a, Result<String, ChannelError>>,
        voice: Option<&'a str>,
        context: Option<&'a TtsContext>,
    ) -> BoxStream<'a, Result<AudioChunk, ChannelError>> {
        let reply = self.1.state().reply();
        let stream = reply.stream;
        let input = reply.microphone_turn();
        let number = input.map(|t| t.number);
        let accepted = input.map(|t| t.accepted);
        let queued = Instant::now();
        let mut words = self.1.show_words.then(|| {
            ReplyText::new(move |text: &str| {
                tracing::debug!(target: TARGET, stream, turn = number, text = ?text, "LLM -> TTS");
            })
        });
        let mut first_text = true;
        let text = text.inspect_ok(move |delta| {
            if let Some(words) = &mut words { words.push(delta); }
            if !delta.trim().is_empty() && first_text {
                first_text = false;
                tracing::debug!(target: TARGET, stream, turn = number, tts_input_wait_ms=queued.elapsed().as_millis(),
                    room_to_text_ms = accepted.map(|at| at.elapsed().as_millis()), "First model text delivered to TTS");
            }
        });
        let audio = self.0.synthesize_stream_input(text.boxed(), voice, context);
        // The channel can queue this stream behind another speaker write.
        futures_util::stream::once(async move { self.measure_reply(reply, queued, audio) })
            .flatten()
            .boxed()
    }
    fn close(&self) -> VoiceFuture<'_> {
        self.0.close()
    }
}

impl Measured {
    fn measure_reply<'a>(
        &'a self,
        reply: Reply,
        queued: Instant,
        audio: BoxStream<'a, Result<AudioChunk, ChannelError>>,
    ) -> BoxStream<'a, Result<AudioChunk, ChannelError>> {
        let started = Instant::now();
        let stream = reply.stream;
        let number = reply.microphone_turn().map(|t| t.number);
        tracing::debug!(target: TARGET, stream, turn = number,
            playback_wait_ms = (started - queued).as_millis(), provider = self.name(), "Reply synthesis started");
        let mut first = true;
        audio
            .inspect_ok(move |chunk| {
                if first && !chunk.data.is_empty() {
                    first = false;
                    self.1.first_pcm(&reply, started, self.name());
                }
            })
            .boxed()
    }
}

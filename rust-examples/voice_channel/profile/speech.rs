//! Observe the first PCM before the local speaker receives the stream.
use super::{Profile, TARGET, Turn};
use futures_util::{StreamExt, TryStreamExt, stream::BoxStream};
use roomkit::{
    ChannelError,
    model::AudioContent,
    voice::{AudioChunk, TtsContext, TtsProvider, VoiceFuture},
};
use roomkit_providers_elevenlabs::ElevenLabsTtsProvider;
use std::{sync::Arc, time::Instant};

pub(super) struct Measured(pub(super) ElevenLabsTtsProvider, pub(super) Profile);
impl TtsProvider for Measured {
    fn name(&self) -> &str {
        self.0.name()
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
        tracing::debug!(target: TARGET, "Greeting synthesis started");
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
        let turn = self.1.state().turn.take();
        let queued = Instant::now();
        let audio = self.0.synthesize_stream_input(text, voice, context);
        // The channel can queue this stream behind another speaker write.
        futures_util::stream::once(async move { self.measure_reply(turn, queued, audio) })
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
        mut turn: Option<Arc<Turn>>,
        queued: Instant,
        audio: BoxStream<'a, Result<AudioChunk, ChannelError>>,
    ) -> BoxStream<'a, Result<AudioChunk, ChannelError>> {
        let started = Instant::now();
        if let Some(t) = &turn {
            tracing::debug!(target: TARGET, turn = t.number,
                playback_wait_ms = (started - queued).as_millis(), "ElevenLabs reply synthesis started");
        }
        audio
            .inspect_ok(move |chunk| {
                if !chunk.data.is_empty()
                    && let Some(t) = turn.take()
                {
                    self.1.first_pcm(t, started);
                }
            })
            .boxed()
    }
}

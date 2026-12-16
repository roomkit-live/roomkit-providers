//! Streaming Phonon speech on the CPU, using local checkpoints and voices.
//!
//! The provider retains the model between utterances. Dropping the returned
//! stream closes the bounded PCM queue and stops the native decoder.
mod config;

use config::Model;
pub use config::PhononTtsConfig;
use futures_util::{
    StreamExt, TryStreamExt,
    stream::{self, BoxStream},
};
use ptts::synth::SpeechOptions;
use roomkit::{
    ChannelError,
    model::AudioContent,
    voice::{AudioChunk, TtsContext, TtsProvider, VoiceFuture, VoiceInfo, filter_voices},
};
use roomkit_providers_speech::{Audio, collect_wav, finish_audio, has_speech, phrases};
use std::{
    fmt,
    sync::{Arc, Mutex},
    thread,
};
use tokio::sync::mpsc;

/// Phonon generates mono signed 16-bit little-endian PCM at this rate.
pub const SAMPLE_RATE: u32 = 24_000;

/// A lazily loaded local model. Clones share the weights and registered voices.
#[derive(Clone)]
pub struct PhononTtsProvider {
    config: Arc<PhononTtsConfig>,
    engine: Arc<Mutex<Option<Model>>>,
}

impl fmt::Debug for PhononTtsProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PhononTtsProvider")
            .field("language", &self.config.language)
            .finish_non_exhaustive()
    }
}

impl PhononTtsProvider {
    /// Check the options. Only warmup, voice discovery and speech open model files.
    ///
    /// # Errors
    /// Unsupported language, quantization, voice name or sampling settings.
    pub fn new(config: PhononTtsConfig) -> Result<Self, ChannelError> {
        config.validate()?;
        Ok(Self {
            config: Arc::new(config),
            engine: Arc::default(),
        })
    }

    // Only called on blocking threads. A stream owns its decoder and needs no
    // lock while it waits for the next frame or the listener.
    fn with_model<T>(
        &self,
        run: impl FnOnce(&mut Model) -> Result<T, ChannelError>,
    ) -> Result<T, ChannelError> {
        let mut slot = self.engine.lock().map_err(|_| "Phonon engine failed")?;
        let model = match slot.as_mut() {
            Some(model) => model,
            None => slot.insert(self.config.load()?),
        };
        run(model)
    }

    fn speak(
        &self,
        text: &str,
        voice: Option<&str>,
        output: &mpsc::Sender<Frame>,
    ) -> Result<(), ChannelError> {
        let stream = self.with_model(|model| {
            let opts = SpeechOptions {
                voice: model.resolve(voice)?,
                ..SpeechOptions::default()
            };
            Ok(model.synth.stream_with(text, &opts)?)
        })?;
        for block in stream {
            let samples = block?;
            if !samples.is_empty() && output.blocking_send(Ok(Some(pcm(&samples)))).is_err() {
                break;
            }
        }
        Ok(())
    }

    fn phrase(&self, text: String, voice: Option<String>) -> Result<Audio<'static>, ChannelError> {
        // A slow or paused reader must not occupy a thread from the shared
        // Python bridge pool. SpeechStream::drop joins the decoder here too.
        let (tx, rx) = mpsc::channel(2);
        let provider = self.clone();
        thread::Builder::new()
            .name("phonon-pcm".into())
            .spawn(move || {
                if !tx.is_closed() {
                    let result = provider.speak(&text, voice.as_deref(), &tx);
                    drop(tx.blocking_send(result.map(|()| None)));
                }
            })?;
        Ok(stream::try_unfold(rx, |mut rx| async move {
            let frame = rx
                .recv()
                .await
                .ok_or("Phonon decoder stopped unexpectedly")??;
            Ok(frame.map(|chunk| (chunk, rx)))
        })
        .boxed())
    }

    fn render<'a>(
        &'a self,
        input: BoxStream<'a, Result<String, ChannelError>>,
        voice: Option<&str>,
    ) -> Audio<'a> {
        let selected = voice
            .filter(|s| !s.is_empty())
            .or_else(|| self.default_voice())
            .map(str::to_owned);
        let frames = input
            .and_then(move |text| std::future::ready(self.phrase(text, selected.clone())))
            .try_flatten()
            .boxed();
        finish_audio(frames, SAMPLE_RATE)
    }
}

// An explicit end distinguishes success from a prematurely terminated worker.
type Frame = Result<Option<AudioChunk>, ChannelError>;

#[expect(clippy::cast_possible_truncation, reason = "clamped PCM fits in i16")]
fn pcm(samples: &[f32]) -> AudioChunk {
    let data = samples
        .iter()
        .flat_map(|s| ((s.clamp(-1., 1.) * 32767.) as i16).to_le_bytes())
        .collect::<Vec<_>>();
    AudioChunk {
        sample_rate: SAMPLE_RATE,
        ..AudioChunk::new(data.into())
    }
}

impl TtsProvider for PhononTtsProvider {
    fn name(&self) -> &'static str {
        "PhononTTS"
    }

    fn default_voice(&self) -> Option<&str> {
        self.config.voice.as_deref().filter(|v| !v.is_empty())
    }

    fn supports_sentence_synthesis(&self) -> bool {
        true
    }

    fn warmup(&self) -> VoiceFuture<'_> {
        let provider = self.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || provider.with_model(|_| Ok(()))).await?
        })
    }

    fn close(&self) -> VoiceFuture<'_> {
        let engine = Arc::clone(&self.engine);
        Box::pin(async move {
            tokio::task::spawn_blocking(move || -> Result<(), ChannelError> {
                let old = engine.lock().map_err(|_| "Phonon engine failed")?.take();
                drop(old);
                Ok(())
            })
            .await?
        })
    }

    fn list_voices<'a>(
        &'a self,
        language: Option<&'a str>,
        gender: Option<&'a str>,
        query: Option<&'a str>,
    ) -> VoiceFuture<'a, Vec<VoiceInfo>> {
        let provider = self.clone();
        Box::pin(async move {
            let voices =
                tokio::task::spawn_blocking(move || provider.with_model(|m| m.voices())).await??;
            Ok(filter_voices(voices, language, gender, query))
        })
    }

    fn synthesize<'a>(
        &'a self,
        text: &'a str,
        voice: Option<&'a str>,
    ) -> VoiceFuture<'a, AudioContent> {
        Box::pin(collect_wav(self.synthesize_stream(text, voice, None), text))
    }

    fn synthesize_stream<'a>(
        &'a self,
        text: &'a str,
        voice: Option<&'a str>,
        _: Option<&'a TtsContext>,
    ) -> Audio<'a> {
        // For complete input Phonon's own tokenizer can choose all boundaries.
        let input = stream::iter(has_speech(text).then(|| Ok(text.to_owned())));
        self.render(input.boxed(), voice)
    }

    // Direct callers may still send raw tokens. VoiceChannel supplies approved
    // sentences to synthesize_stream through StreamingTtsAdapter instead.
    fn synthesize_stream_input<'a>(
        &'a self,
        text: BoxStream<'a, Result<String, ChannelError>>,
        voice: Option<&'a str>,
        _: Option<&'a TtsContext>,
    ) -> Audio<'a> {
        self.render(phrases(text), voice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn missing() -> PhononTtsProvider {
        PhononTtsProvider::new(PhononTtsConfig::new("./no-such-phonon-checkpoint", "fr")).unwrap()
    }

    #[test]
    fn rejects_unsupported_options_before_loading() {
        let mut config = PhononTtsConfig::new("missing", "unknown");
        assert!(PhononTtsProvider::new(config.clone()).is_err());
        config.language = "fr".into();
        config.temperature = Some(f32::NAN);
        assert!(PhononTtsProvider::new(config.clone()).is_err());
        config.temperature = Some(0.0);
        config.quant = Some("unsupported".into());
        assert!(PhononTtsProvider::new(config).is_err());
    }

    #[test]
    fn signed_little_endian_pcm_matches_the_reference_runtime() {
        let frame = pcm(&[-2., -0.5, 0., 0.5, 2.]);
        let bytes = [-32767_i16, -16383, 0, 16383, 32767]
            .map(i16::to_le_bytes)
            .concat();
        assert_eq!(frame.data.as_ref(), bytes);
        assert_eq!((frame.sample_rate, frame.channels), (24_000, 1));
        assert_eq!(frame.format, "pcm_s16le");
        assert!(!frame.is_final);
    }

    #[tokio::test]
    async fn silence_needs_no_model_and_ends_once() {
        let provider = missing();
        let mut stream = provider.synthesize_stream("  ", None, None);
        let end = stream.try_next().await.unwrap().unwrap();
        assert!(end.is_final && end.data.is_empty());
        assert_eq!(end.sample_rate, SAMPLE_RATE);
        assert!(stream.next().await.is_none());
        let clip = provider.synthesize("", None).await.unwrap();
        assert_eq!(clip.duration_seconds, Some(0.0));
        assert!(clip.url.starts_with("data:audio/wav;base64,UklGR"));
    }

    #[tokio::test]
    async fn propagates_the_original_failure_without_a_false_final_frame() {
        let provider = missing();
        let text = stream::iter([Ok("unfinished".into()), Err("text source failed".into())]);
        let mut stream = provider.synthesize_stream_input(text.boxed(), None, None);
        assert_eq!(
            stream.try_next().await.unwrap_err().to_string(),
            "text source failed"
        );
        assert!(stream.next().await.is_none());
        let mut audio = provider.synthesize_stream("Bonjour.", None, None);
        assert!(
            audio
                .try_next()
                .await
                .unwrap_err()
                .to_string()
                .contains("no checkpoint")
        );
        assert!(audio.next().await.is_none());
        assert!(provider.warmup().await.is_err());
        provider.close().await.unwrap();
        provider.close().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires the local Phonon 40M French snapshot"]
    async fn cached_model_streams_before_input_ends_and_survives_interruption() {
        let provider = PhononTtsProvider::new(PhononTtsConfig::new("phonon-40m-fr", "fr")).unwrap();
        provider.warmup().await.unwrap();
        let adapter = roomkit::voice::StreamingTtsAdapter::new(Arc::new(provider.clone())).unwrap();
        let approved = stream::iter([Ok("Bonjour".into())]).chain(stream::pending());
        let mut speech = adapter.synthesize_stream_input(approved.boxed(), None, None);
        let first = speech.try_next().await.unwrap().unwrap();
        assert!(!first.is_final && !first.data.is_empty());
        drop(speech);
        let text = stream::iter([Ok("Bon".into()), Ok("jour !".into())]).chain(stream::pending());
        let mut audio = provider.synthesize_stream_input(text.boxed(), None, None);
        let first = audio.try_next().await.unwrap().unwrap();
        assert!(!first.is_final && !first.data.is_empty());
        drop(audio);
        let clip = provider.synthesize("À bientôt.", None).await.unwrap();
        assert!(clip.duration_seconds.unwrap() > 0.);
        assert!(
            provider
                .synthesize("Test.", Some("missing-voice"))
                .await
                .is_err()
        );
        provider.close().await.unwrap();
        provider.warmup().await.unwrap();
        provider.close().await.unwrap();
    }
}

//! Local French streaming speech recognition.
mod decoder;
mod model;

use decoder::Decoder;
use futures_util::{
    StreamExt, TryStreamExt,
    stream::{self, BoxStream},
};
use roomkit::{
    ChannelError,
    voice::{AudioChunk, SttAudio, SttProvider, TranscriptionResult, VoiceFuture},
};
use sherpa_onnx::OnlineRecognizer;
use std::{
    collections::VecDeque,
    fmt,
    path::Path,
    sync::{Arc, Mutex, PoisonError},
};

const BLOCK_BYTES: usize = 3200;

type Audio<'a> = BoxStream<'a, Result<AudioChunk, ChannelError>>;
type Results<'a> = BoxStream<'a, Result<TranscriptionResult, ChannelError>>;

/// Local speech recognition with one independent decoder per input stream.
pub struct SherpaOnnxSttProvider {
    model: Mutex<Option<Arc<OnlineRecognizer>>>,
}

impl fmt::Debug for SherpaOnnxSttProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SherpaOnnxSttProvider")
            .finish_non_exhaustive()
    }
}

impl SherpaOnnxSttProvider {
    /// Load the French Kroko Zipformer from its extracted catalog directory.
    /// The model expects 16 kHz mono PCM16 and runs on CPU.
    ///
    /// # Errors
    /// Returns an error if any required file is missing or incompatible.
    pub fn kroko_fr(directory: impl AsRef<Path>) -> Result<Self, ChannelError> {
        Ok(Self {
            model: Mutex::new(Some(Arc::new(model::load(directory.as_ref())?))),
        })
    }

    fn session<'a>(
        &self,
        audio: Audio<'a>,
        language: Option<&str>,
    ) -> Result<Session<'a>, ChannelError> {
        if let Some(language) = language
            && !language
                .trim()
                .split(['-', '_'])
                .next()
                .is_some_and(|l| l.eq_ignore_ascii_case("fr"))
        {
            return Err("Kroko French STT recognizes French only".into());
        }
        let model = self
            .model
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(Arc::clone)
            .ok_or("SherpaOnnxSTT is closed")?;
        Ok(Session {
            audio,
            decoder: Decoder::new(model),
            remainder: None,
            pending: VecDeque::new(),
            done: false,
        })
    }
}
struct Session<'a> {
    audio: Audio<'a>,
    decoder: Decoder,
    remainder: Option<AudioChunk>,
    pending: VecDeque<TranscriptionResult>,
    done: bool,
}

fn validate(chunk: &AudioChunk) -> Result<(), ChannelError> {
    if chunk.data.is_empty() {
        return Ok(());
    }
    if chunk.sample_rate != 16_000
        || chunk.channels != 1
        || !matches!(chunk.format.as_str(), "pcm_s16le" | "pcm")
        || !chunk.data.len().is_multiple_of(2)
    {
        return Err("Kroko French STT expects 16 kHz mono signed little-endian PCM16".into());
    }
    Ok(())
}

impl Session<'_> {
    async fn read_block(&mut self) -> Result<Option<AudioChunk>, ChannelError> {
        let mut chunk = if let Some(remaining) = self.remainder.take() {
            remaining
        } else {
            let Some(incoming) = self.audio.try_next().await? else {
                return Ok(None);
            };
            validate(&incoming)?;
            incoming
        };
        // Bound the work that can outlive cancellation even for a whole recording in one chunk.
        if chunk.data.len() > BLOCK_BYTES {
            let data = chunk.data.split_to(BLOCK_BYTES);
            let block = AudioChunk {
                data,
                is_final: false,
                ..chunk.clone()
            };
            self.remainder = Some(chunk);
            return Ok(Some(block));
        }
        Ok(Some(chunk))
    }

    async fn next(mut self) -> Result<Option<(TranscriptionResult, Self)>, ChannelError> {
        loop {
            if let Some(result) = self.pending.pop_front() {
                return Ok(Some((result, self)));
            }
            if self.done {
                return Ok(None);
            }
            let chunk = self.read_block().await?;
            self.done = chunk.as_ref().is_none_or(|c| c.is_final);
            let done = self.done;
            let mut decoder = self.decoder;
            let mut pending = self.pending;
            (self.decoder, self.pending) =
                tokio::task::spawn_blocking(move || -> Result<_, ChannelError> {
                    if let Some(chunk) = chunk {
                        decoder.feed(&chunk, &mut pending)?;
                    }
                    if done {
                        decoder.finish(&mut pending)?;
                    }
                    Ok((decoder, pending))
                })
                .await??;
        }
    }
}

impl SttProvider for SherpaOnnxSttProvider {
    fn name(&self) -> &'static str {
        "SherpaOnnxSTT"
    }
    fn supports_streaming(&self) -> bool {
        true
    }
    fn supports_speech_end(&self) -> bool {
        true
    }
    fn keeps_stream_across_turns(&self) -> bool {
        true
    }

    fn close(&self) -> VoiceFuture<'_> {
        Box::pin(async {
            self.model
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            Ok(())
        })
    }

    fn transcribe_stream<'a>(&'a self, audio: Audio<'a>, language: Option<&'a str>) -> Results<'a> {
        stream::once(async move {
            self.session(audio, language)
                .map(|s| stream::try_unfold(s, Session::next))
        })
        .try_flatten()
        .boxed()
    }

    fn transcribe<'a>(
        &'a self,
        audio: SttAudio,
        language: Option<&'a str>,
    ) -> VoiceFuture<'a, TranscriptionResult> {
        Box::pin(async move {
            let chunk = match audio {
                SttAudio::Chunk(c) => c,
                SttAudio::Frame(f) if f.sample_width == 2 => {
                    let mut chunk = AudioChunk::new(f.data);
                    chunk.sample_rate = f.sample_rate;
                    chunk.channels = f.channels;
                    chunk
                }
                SttAudio::Frame(_) | SttAudio::Content(_) => {
                    return Err("Kroko French STT expects decoded PCM16 audio".into());
                }
            };
            let mut results = self.transcribe_stream(stream::iter([Ok(chunk)]).boxed(), language);
            let mut turns = Vec::new();
            while let Some(result) = results.try_next().await? {
                if result.is_final {
                    turns.push(result.text);
                }
            }
            Ok(TranscriptionResult {
                language: Some("fr".into()),
                ..TranscriptionResult::new(turns.join(" "))
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_the_entire_chunk_before_native_decoding() {
        let mut chunk = AudioChunk::new(vec![0; BLOCK_BYTES + 1].into());
        assert!(validate(&chunk).is_err());
        chunk.data = vec![0; BLOCK_BYTES].into();
        assert!(validate(&chunk).is_ok());
        chunk.format = "opus".into();
        assert!(validate(&chunk).is_err());
        chunk.format = "pcm_s16le".into();
        chunk.sample_rate = 8000;
        assert!(validate(&chunk).is_err());
    }
}

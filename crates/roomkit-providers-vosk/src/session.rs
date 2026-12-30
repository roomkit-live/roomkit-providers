//! What one stream hears, a block at a time.
use crate::{VoskError, ffi::Recognizer};
use bytes::Bytes;
use futures_util::{TryStreamExt, stream::BoxStream};
use roomkit::{
    ChannelError,
    voice::{AudioChunk, TranscriptionResult},
};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::VecDeque;
use tokio::task::spawn_blocking;

/// A tenth of a second: what is still computed after a call is dropped.
const BLOCK: usize = 3_200;
/// The word that Vosk writes in place of those out of its list.
pub(crate) const UNKNOWN: &str = "[unk]";

pub(crate) struct Session<'a> {
    audio: BoxStream<'a, Result<AudioChunk, ChannelError>>,
    ear: Ear,
    pcm: Bytes,
    ended: bool,
    ready: VecDeque<TranscriptionResult>,
}

impl<'a> Session<'a> {
    pub(crate) fn new(audio: BoxStream<'a, Result<AudioChunk, ChannelError>>, ear: Ear) -> Self {
        Self {
            audio,
            ear,
            pcm: Bytes::new(),
            ended: false,
            ready: VecDeque::new(),
        }
    }

    pub(crate) async fn next(
        mut self,
    ) -> Result<Option<(TranscriptionResult, Self)>, ChannelError> {
        loop {
            if let Some(result) = self.ready.pop_front() {
                return Ok(Some((result, self)));
            }
            if self.pcm.is_empty() {
                if self.ended {
                    return Ok(None);
                }
                if let Some(chunk) = self.audio.try_next().await? {
                    self.ended = chunk.is_final;
                    self.pcm = pcm(chunk)?;
                } else {
                    self.ended = true;
                }
            }
            let block = self.pcm.split_to(self.pcm.len().min(BLOCK));
            let last = self.ended && self.pcm.is_empty();
            let mut ear = self.ear;
            (self.ear, self.ready) = spawn_blocking(move || {
                let heard = ear.hear(&block, last)?;
                Ok::<_, VoskError>((ear, heard))
            })
            .await??;
        }
    }
}

/// The sound of a chunk in the only form that the recognizer takes.
pub(crate) fn pcm(chunk: AudioChunk) -> Result<Bytes, VoskError> {
    let form = (chunk.sample_rate, chunk.channels, chunk.format.as_str());
    let known = matches!(form, (16_000, 1, "pcm_s16le" | "pcm"));
    // The end of a stream may come alone, without sound.
    if chunk.data.is_empty() || (known && chunk.data.len().is_multiple_of(2)) {
        Ok(chunk.data)
    } else {
        Err(VoskError::Audio)
    }
}

/// A recognizer, and what it takes to believe it.
pub(crate) struct Ear {
    pub(crate) recognizer: Recognizer,
    /// It listens for a list of phrases.
    pub(crate) limited: bool,
    pub(crate) min_confidence: f64,
    pub(crate) last_partial: String,
}

impl Ear {
    fn hear(&mut self, pcm: &[u8], last: bool) -> Result<VecDeque<TranscriptionResult>, VoskError> {
        let mut heard = VecDeque::new();
        if !pcm.is_empty() {
            if self.recognizer.accept(pcm)? {
                let said = self.recognizer.result()?;
                heard.extend(self.end(&said)?);
            } else {
                let said = self.recognizer.partial()?;
                heard.extend(self.partial(&said)?);
            }
        }
        if last {
            let said = self.recognizer.final_result()?;
            heard.extend(self.end(&said)?);
        }
        Ok(heard)
    }

    fn partial(&mut self, said: &str) -> Result<Option<TranscriptionResult>, VoskError> {
        #[derive(Deserialize)]
        struct Partial {
            partial: String,
        }
        let said: Partial = serde_json::from_str(said).map_err(|_| VoskError::Inference)?;
        let text = words(&said.partial, self.limited);
        if text.is_empty() || text == self.last_partial {
            return Ok(None);
        }
        self.last_partial.clone_from(&text);
        Ok(Some(TranscriptionResult {
            is_final: false,
            ..TranscriptionResult::new(text)
        }))
    }

    /// Nothing after a silence, unless something was announced.
    fn end(&mut self, said: &str) -> Result<Option<TranscriptionResult>, VoskError> {
        let announced = !std::mem::take(&mut self.last_partial).is_empty();
        let result = believe(said, self.limited, self.min_confidence)?;
        Ok((announced || !result.text.is_empty()).then_some(result))
    }
}

/// Read a complete result. Its text is empty when it is not to be believed.
fn believe(said: &str, limited: bool, min: f64) -> Result<TranscriptionResult, VoskError> {
    #[derive(Deserialize)]
    struct Said {
        text: String,
        #[serde(default)]
        result: Vec<Map<String, Value>>,
    }
    let said: Said = serde_json::from_str(said).map_err(|_| VoskError::Inference)?;
    let confidence = said
        .result
        .iter()
        .filter_map(|word| word.get("conf")?.as_f64())
        .reduce(f64::min);
    let mut result = TranscriptionResult::new("");
    result.is_speech_end = true;
    if confidence.is_none_or(|confidence| confidence >= min) {
        result.text = words(&said.text, limited);
    }
    if !result.text.is_empty() {
        result.confidence = confidence;
        result.words = said.result;
    }
    Ok(result)
}

/// The words without the unknown ones. In a list of phrases, one unknown word
/// says that something else was said: "do not open" is not "open".
fn words(text: &str, limited: bool) -> String {
    if limited && text.split_whitespace().any(|word| word == UNKNOWN) {
        return String::new();
    }
    let known: Vec<_> = text.split_whitespace().filter(|w| *w != UNKNOWN).collect();
    known.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAID: &str = r#"{"result":[
        {"conf":0.95,"end":0.9,"start":0.3,"word":"je"},
        {"conf":0.6,"end":1.2,"start":0.9,"word":"confirme"}],"text":"je confirme"}"#;

    #[test]
    fn a_result_is_as_sure_as_its_least_sure_word() {
        let result = believe(SAID, true, 0.6).unwrap();
        assert_eq!(result.text, "je confirme");
        assert_eq!(result.confidence, Some(0.6));
        assert_eq!(result.words.len(), 2);
        assert!(result.is_final && result.is_speech_end);
        let doubt = believe(SAID, true, 0.61).unwrap();
        assert!(doubt.text.is_empty() && doubt.words.is_empty());
        assert!(believe("{", true, 0.0).is_err());
    }

    #[test]
    fn a_word_out_of_the_list_refuses_the_phrase_around_it() {
        assert_eq!(words("[unk] ouvre youtube", true), "");
        assert_eq!(words("[unk] ouvre youtube", false), "ouvre youtube");
        assert_eq!(words("oui non", true), "oui non");
    }
}

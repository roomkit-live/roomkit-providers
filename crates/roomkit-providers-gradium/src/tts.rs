use crate::{GradiumTtsConfig, wire};
use base64::{Engine, engine::general_purpose::STANDARD};
use bytes::Bytes;
use futures_util::{
    StreamExt, TryStreamExt,
    stream::{self, BoxStream},
};
use roomkit::voice::{VoiceInfo, filter_voices};
use roomkit::{
    ChannelError,
    model::AudioContent,
    voice::{AudioChunk, DialogueTurn, TtsContext, TtsProvider, VoiceFuture, dialogue_transcript},
};
use roomkit_providers_client::realtime::Socket;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use tokio::time::{Instant, sleep_until};

mod catalog;
mod dialogue;
mod output;
pub use dialogue::GradiumDialogueEvent;

const DRAIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

type Text<'a> = BoxStream<'a, Result<String, ChannelError>>;
type Audio<'a> = BoxStream<'a, Result<AudioChunk, ChannelError>>;

/// Gradium streaming synthesis. Each reply owns its socket, including on cancellation.
#[derive(Debug)]
pub struct GradiumTtsProvider {
    config: GradiumTtsConfig,
    url: String,
    rate: u32,
    turn_gap: Option<u8>,
    padding_bonus: Option<f64>,
    output: output::Output,
    settings: serde_json::Map<String, Value>,
    voices: tokio::sync::OnceCell<Vec<VoiceInfo>>,
}

impl GradiumTtsProvider {
    /// Direct this provider at a local peer for offline integration tests.
    ///
    /// # Errors
    /// Refuses addresses outside loopback.
    #[doc(hidden)]
    pub fn point_at(&mut self, peer: std::net::SocketAddr) -> Result<(), ChannelError> {
        self.url = wire::loopback(peer, "tts")?;
        self.voices.take();
        Ok(())
    }

    /// Configure conversational PCM synthesis.
    ///
    /// # Errors
    /// Returns an error for an invalid region or unsupported output format.
    pub fn new(config: GradiumTtsConfig) -> Result<Self, ChannelError> {
        let url = wire::endpoint(&config.region, "tts")?;
        let output = output::Output::parse(&config.output_format)?;
        Ok(Self {
            config,
            url,
            rate: output.rate,
            output,
            settings: serde_json::Map::new(),
            voices: tokio::sync::OnceCell::new(),
            turn_gap: None,
            padding_bonus: None,
        })
    }

    /// Additional JSON parameters for single-speaker synthesis.
    #[must_use]
    pub fn with_settings(mut self, settings: serde_json::Map<String, Value>) -> Self {
        self.settings = settings;
        self
    }

    async fn connect(&self, setup: &Value) -> Result<Socket, ChannelError> {
        let (socket, ready) =
            wire::open(&self.url, &self.config.api_key, setup, wire::IO_TIMEOUT).await?;
        if let Some(rate) = ready.get("sample_rate")
            && rate.as_u64() != Some(u64::from(self.rate))
        {
            return Err("Gradium returned an unexpected PCM sample rate".into());
        }
        Ok(socket)
    }

    fn render<'a>(&'a self, text: Text<'a>, voice: Option<&'a str>) -> Audio<'a> {
        stream::once(async move {
            let c = &self.config;
            let voice = voice.filter(|s| !s.is_empty()).unwrap_or(&c.voice_id);
            let voice_key = if voice == "default" {
                "voice"
            } else {
                "voice_id"
            };
            let output = if c.output_format == "wav" {
                "pcm"
            } else {
                &c.output_format
            };
            let mut setup = json!({"type":"setup", "model_name":c.model_name,
                "output_format":output,(voice_key):voice});
            if !self.settings.is_empty() {
                setup
                    .as_object_mut()
                    .ok_or("invalid Gradium setup")?
                    .insert("json_config".into(), Value::Object(self.settings.clone()));
            }
            let socket = self.connect(&setup).await?;
            let rate = self.rate;
            let session = Session {
                socket,
                text,
                rate,
                format: self.output.format,
                pending: String::new(),
                sent_eos: false,
                finished: false,
                deadline: Instant::now(),
            };
            Ok::<_, ChannelError>(stream::try_unfold(session, Session::next).boxed())
        })
        .try_flatten()
        .boxed()
    }
}

struct Session<'a> {
    socket: Socket,
    text: Text<'a>,
    rate: u32,
    format: &'static str,
    pending: String,
    sent_eos: bool,
    finished: bool,
    deadline: Instant,
}

impl Session<'_> {
    async fn next(mut self) -> Result<Option<(AudioChunk, Self)>, ChannelError> {
        if self.finished {
            return Ok(None);
        }
        loop {
            tokio::select! {
                event = wire::receive(&mut self.socket) => {
                    if let Some(chunk) = self.audio(&event?)? { return Ok(Some((chunk, self))); }
                }
                piece = self.text.try_next(), if !self.sent_eos => self.feed(piece?).await?,
                () = sleep_until(self.deadline), if self.sent_eos => {
                    return Err("timed out draining Gradium synthesis".into());
                }
            }
        }
    }

    async fn feed(&mut self, text: Option<String>) -> Result<(), ChannelError> {
        if let Some(part) = text {
            self.pending.push_str(&part);
            // A model token can end in the middle of a word. Preserve punctuation and spaces.
            if let Some((at, space)) = self.pending.rmatch_indices(char::is_whitespace).next() {
                let tail = self.pending.split_off(at + space.len());
                let words = std::mem::replace(&mut self.pending, tail);
                wire::write(&mut self.socket, &json!({"type":"text","text":words})).await?;
            }
        } else {
            if !self.pending.is_empty() {
                wire::write(
                    &mut self.socket,
                    &json!({"type":"text","text":self.pending}),
                )
                .await?;
            }
            wire::write(&mut self.socket, &json!({"type":"end_of_stream"})).await?;
            self.sent_eos = true;
            self.deadline = Instant::now() + DRAIN_TIMEOUT;
        }
        Ok(())
    }

    fn audio(&mut self, evt: &Value) -> Result<Option<AudioChunk>, ChannelError> {
        let bytes = match evt["type"].as_str() {
            Some("audio") => {
                let data = if self.format == "pcm_s16le" {
                    pcm(evt)?
                } else {
                    decode(evt)?
                };
                if data.is_empty() {
                    return Ok(None);
                }
                if self.sent_eos {
                    self.deadline = Instant::now() + DRAIN_TIMEOUT;
                }
                data
            }
            Some("end_of_stream") if self.sent_eos => {
                self.finished = true;
                Bytes::new()
            }
            Some("end_of_stream") => {
                return Err("Gradium ended synthesis before the text stream closed".into());
            }
            _ => return Ok(None),
        };
        let mut chunk = AudioChunk::new(bytes);
        chunk.sample_rate = self.rate;
        self.format.clone_into(&mut chunk.format);
        chunk.is_final = self.finished;
        Ok(Some(chunk))
    }
}

fn decode(evt: &Value) -> Result<Bytes, ChannelError> {
    let b64 = evt["audio"]
        .as_str()
        .ok_or("Gradium audio message has no audio")?;
    Ok(Bytes::from(STANDARD.decode(b64)?))
}
fn pcm(evt: &Value) -> Result<Bytes, ChannelError> {
    let data = decode(evt)?;
    if !data.len().is_multiple_of(2) {
        return Err("Gradium returned an incomplete PCM sample".into());
    }
    Ok(data)
}

impl TtsProvider for GradiumTtsProvider {
    fn list_voices<'a>(
        &'a self,
        language: Option<&'a str>,
        gender: Option<&'a str>,
        query: Option<&'a str>,
    ) -> VoiceFuture<'a, Vec<VoiceInfo>> {
        Box::pin(async move {
            let voices = self.voices.get_or_try_init(|| self.lookup()).await?;
            Ok(filter_voices(voices.clone(), language, gender, query))
        })
    }
    fn max_dialogue_speakers(&self) -> usize {
        3
    }
    fn supports_dialogue_streaming(&self) -> bool {
        true
    }
    fn synthesize_dialogue<'a>(
        &'a self,
        turns: &'a [DialogueTurn],
        voices: &'a BTreeMap<String, String>,
    ) -> VoiceFuture<'a, AudioContent> {
        Box::pin(async move {
            roomkit_providers_speech::collect_wav(
                self.script(turns, voices),
                &dialogue_transcript(turns),
            )
            .await
        })
    }
    fn synthesize_dialogue_stream<'a>(
        &'a self,
        turns: &'a [DialogueTurn],
        voices: &'a BTreeMap<String, String>,
    ) -> Audio<'a> {
        self.script(turns, voices)
    }
    fn synthesize_dialogue_stream_input<'a>(
        &'a self,
        turns: BoxStream<'a, Result<DialogueTurn, ChannelError>>,
        voices: &'a BTreeMap<String, String>,
    ) -> Audio<'a> {
        dialogue::mix(self.dialogue_events(turns, voices, false), self.rate)
    }

    fn name(&self) -> &'static str {
        "GradiumTTS"
    }
    fn default_voice(&self) -> Option<&str> {
        Some(&self.config.voice_id)
    }
    fn supports_streaming_input(&self) -> bool {
        true
    }
    fn synthesize_stream<'a>(
        &'a self,
        text: &'a str,
        voice: Option<&'a str>,
        _: Option<&'a TtsContext>,
    ) -> Audio<'a> {
        self.render(stream::iter([Ok(text.to_owned())]).boxed(), voice)
    }
    fn synthesize_stream_input<'a>(
        &'a self,
        text: Text<'a>,
        voice: Option<&'a str>,
        _: Option<&'a TtsContext>,
    ) -> Audio<'a> {
        self.render(text, voice)
    }
    fn synthesize<'a>(
        &'a self,
        text: &'a str,
        voice: Option<&'a str>,
    ) -> VoiceFuture<'a, AudioContent> {
        Box::pin(async move {
            let mut input = self.synthesize_stream(text, voice, None);
            if self.config.output_format == "wav" {
                return roomkit_providers_speech::collect_wav(input, text).await;
            }
            let mut data = Vec::new();
            while let Some(chunk) = input.try_next().await? {
                data.extend_from_slice(&chunk.data);
            }
            let mime = self.output.mime;
            let mut result =
                AudioContent::new(format!("data:{mime};base64,{}", STANDARD.encode(&data)))?;
            result.mime_type = mime.into();
            result.transcript = Some(text.to_owned());
            if self.output.format == "opus" {
                return Ok(result);
            }
            let width = if self.output.format == "pcm_s16le" {
                2
            } else {
                1
            };
            let samples = u64::try_from(data.len() / width)?;
            let rate = u64::from(self.rate);
            let duration = std::time::Duration::from_secs(samples / rate)
                + std::time::Duration::from_nanos((samples % rate) * 1_000_000_000 / rate);
            result.duration_seconds = Some(duration.as_secs_f64());
            Ok(result)
        })
    }
}

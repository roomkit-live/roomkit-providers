//! Speech endpoints are independent of Mistral chat completions.
#![expect(
    clippy::indexing_slicing,
    reason = "serde_json reads missing keys as null and writes target locally constructed objects"
)]
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{StreamExt, TryStreamExt, stream};
use reqwest::multipart::{Form, Part};
use roomkit::{
    ChannelError,
    model::AudioContent,
    voice::{
        AudioChunk, SttAudio, SttProvider, TranscriptionResult, TtsContext, TtsProvider,
        VoiceFuture,
    },
};
use roomkit_providers_client::realtime::{Socket, dial, send};
use roomkit_providers_speech::{
    Audio, collect_wav_bounded, finish_audio, pcm_wav,
    remote::{self, Http, Results, Wire},
};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

type Result<T> = std::result::Result<T, ChannelError>;
const API: &str = "https://api.mistral.ai/v1/audio";
const REALTIME: &str = "wss://api.mistral.ai/v1/audio/transcriptions/realtime";

/// File and streaming transcription settings. Aliases follow Mistral's 3.x release.
#[derive(Clone)]
pub struct VoxtralSTTConfig {
    key: String,
    /// File model, e.g. `voxtral-small-transcribe-3`.
    pub model: String,
    /// Streaming model, independently selectable.
    pub realtime_model: String,
    /// Optional BCP-47 language hint.
    pub language: Option<String>,
    /// Vocabulary hints for both endpoints.
    pub context_bias: Vec<String>,
    /// Target delay in milliseconds, 80 through 1200 or 2400.
    pub streaming_delay_ms: u32,
}
impl VoxtralSTTConfig {
    /// Use the Mini models for files and live audio.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            key: api_key.into(),
            model: "voxtral-mini-transcribe-3".into(),
            realtime_model: "voxtral-mini-transcribe-realtime-3".into(),
            language: None,
            context_bias: vec![],
            streaming_delay_ms: 480,
        }
    }
    fn language<'a>(&'a self, language: Option<&'a str>) -> Option<&'a str> {
        language
            .or(self.language.as_deref())?
            .split('-')
            .next()
            .filter(|s| !s.is_empty())
    }
}
impl std::fmt::Debug for VoxtralSTTConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoxtralSTTConfig")
            .field("model", &self.model)
            .field("realtime_model", &self.realtime_model)
            .finish_non_exhaustive()
    }
}
/// Voxtral file recognition and realtime transcription of one utterance per stream.
#[derive(Debug)]
pub struct VoxtralSTTProvider {
    config: VoxtralSTTConfig,
    http: Http,
    rest: String,
    ws: String,
}
impl VoxtralSTTProvider {
    /// # Errors
    /// Rejects empty model IDs, unsupported delay and invalid credentials.
    pub fn new(config: VoxtralSTTConfig) -> Result<Self> {
        if config.model.trim().is_empty()
            || config.realtime_model.trim().is_empty()
            || !matches!(config.streaming_delay_ms, 80..=1200 | 2400)
        {
            return Err("invalid Voxtral transcription settings".into());
        }
        Ok(Self {
            http: Http::new("Bearer", &config.key)?,
            config,
            rest: format!("{API}/transcriptions"),
            ws: REALTIME.into(),
        })
    }
}
impl SttProvider for VoxtralSTTProvider {
    fn name(&self) -> &'static str {
        "VoxtralSTT"
    }
    fn supports_streaming(&self) -> bool {
        true
    }
    fn supports_language_override(&self) -> bool {
        true
    }
    fn transcribe<'a>(
        &'a self,
        audio: SttAudio,
        language: Option<&'a str>,
    ) -> VoiceFuture<'a, TranscriptionResult> {
        Box::pin(async move {
            let c = remote::samples(audio)?;
            let file = Part::bytes(pcm_wav(&c.data, c.sample_rate)?)
                .file_name("audio.wav")
                .mime_str("audio/wav")?;
            let mut form = Form::new()
                .text("model", self.config.model.clone())
                .part("file", file);
            if let Some(lang) = self.config.language(language) {
                form = form.text("language", lang.to_owned());
            }
            for term in &self.config.context_bias {
                form = form.text("context_bias", term.clone());
            }
            let reply: Value = self
                .http
                .post(&self.rest)
                .await?
                .multipart(form)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            let mut result = TranscriptionResult::new(
                reply["text"].as_str().ok_or("missing Voxtral transcript")?,
            );
            result.is_final = true;
            Ok(result)
        })
    }
    fn transcribe_stream<'a>(&'a self, audio: Audio<'a>, language: Option<&'a str>) -> Results<'a> {
        remote::recognize(
            audio,
            Session {
                provider: self,
                language: self.config.language(language),
                text: String::new(),
            },
        )
    }
}
struct Session<'a> {
    provider: &'a VoxtralSTTProvider,
    language: Option<&'a str>,
    text: String,
}
async fn expect_session(socket: &mut Socket, kind: &str) -> Result<()> {
    while let Some(frame) = socket.try_next().await? {
        match frame {
            Message::Text(raw) => {
                let v: Value = serde_json::from_str(&raw)?;
                if v["type"] == kind {
                    return Ok(());
                }
                if v["type"] == "error" {
                    break;
                }
            }
            Message::Close(_) => break,
            Message::Binary(_) | Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {}
        }
    }
    Err("Voxtral session negotiation failed".into())
}
impl Wire for Session<'_> {
    async fn open(&self, rate: u32) -> Result<Socket> {
        if !matches!(rate, 8000 | 16000 | 22050 | 24000 | 44100 | 48000) {
            return Err("unsupported Voxtral sample rate".into());
        }
        let cfg = &self.provider.config;
        let mut url = reqwest::Url::parse(&self.provider.ws)?;
        url.query_pairs_mut()
            .append_pair("model", &cfg.realtime_model);
        let mut ws = dial(
            url.as_str(),
            "authorization",
            &format!("Bearer {}", cfg.key),
            "Voxtral",
        )
        .await?;
        expect_session(&mut ws, "session.created").await?;
        let mut settings = json!({"audio_format":{"encoding":"pcm_s16le","sample_rate":rate},"target_streaming_delay_ms":cfg.streaming_delay_ms});
        if let Some(lang) = self.language {
            settings["language"] = json!(lang);
        }
        if !cfg.context_bias.is_empty() {
            settings["context_bias"] = json!(cfg.context_bias);
        }
        send(
            &mut ws,
            &json!({"type":"session.update","session":settings}),
        )
        .await?;
        expect_session(&mut ws, "session.updated").await?;
        Ok(ws)
    }
    fn audio(&self, c: AudioChunk) -> Message {
        Message::text(
            json!({"type":"input_audio.append","audio":STANDARD.encode(c.data)}).to_string(),
        )
    }
    fn finish(&self) -> Value {
        json!({"type":"input_audio.end"})
    }
    fn receive(&mut self, msg: &Value) -> Result<(Option<TranscriptionResult>, bool)> {
        let done = match msg["type"].as_str() {
            Some("transcription.text.delta") => {
                self.text
                    .push_str(msg["text"].as_str().ok_or("invalid Voxtral delta")?);
                false
            }
            Some("transcription.done") => {
                if let Some(text) = msg["text"].as_str().filter(|t| !t.is_empty()) {
                    text.clone_into(&mut self.text);
                }
                true
            }
            Some("error") => return Err("Voxtral realtime transcription failed".into()),
            _ => return Ok((None, false)),
        };
        let mut r = TranscriptionResult::new(self.text.clone());
        r.is_final = done;
        r.is_speech_end = done;
        Ok((Some(r), done))
    }
}

/// Speech generation settings.
#[derive(Clone)]
pub struct VoxtralTTSConfig {
    key: String,
    /// Speech generation model.
    pub model: String,
    /// Voice ID or preset.
    pub voice: String,
    /// Optional expressiveness multiplier.
    pub expressiveness: Option<f32>,
}
impl VoxtralTTSConfig {
    /// Select the Mini TTS 3 alias and the standard voice.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            key: api_key.into(),
            model: "voxtral-mini-tts-3".into(),
            voice: "voice_478".into(),
            expressiveness: None,
        }
    }
}
impl std::fmt::Debug for VoxtralTTSConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoxtralTTSConfig")
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}
/// Voxtral streamed PCM16 and complete WAV synthesis.
#[derive(Debug)]
pub struct VoxtralTTSProvider {
    config: VoxtralTTSConfig,
    http: Http,
    rest: String,
}
impl VoxtralTTSProvider {
    /// # Errors
    /// Rejects missing credentials, model or voice and invalid expressiveness.
    pub fn new(config: VoxtralTTSConfig) -> Result<Self> {
        if config.model.trim().is_empty()
            || config.voice.trim().is_empty()
            || config
                .expressiveness
                .is_some_and(|n| !n.is_finite() || n < 1.0)
        {
            return Err("invalid Voxtral speech settings".into());
        }
        Ok(Self {
            http: Http::new("Bearer", &config.key)?,
            config,
            rest: format!("{API}/speech"),
        })
    }
}
impl TtsProvider for VoxtralTTSProvider {
    fn name(&self) -> &'static str {
        "VoxtralTTS"
    }
    fn default_voice(&self) -> Option<&str> {
        Some(&self.config.voice)
    }
    fn synthesize<'a>(
        &'a self,
        text: &'a str,
        voice: Option<&'a str>,
    ) -> VoiceFuture<'a, AudioContent> {
        Box::pin(collect_wav_bounded(
            self.synthesize_stream(text, voice, None),
            text,
            128 * 1024 * 1024,
        ))
    }
    fn synthesize_stream<'a>(
        &'a self,
        text: &'a str,
        voice: Option<&'a str>,
        _context: Option<&'a TtsContext>,
    ) -> Audio<'a> {
        let audio = stream::once(async move {
            let mut body = json!({
                "model": self.config.model,
                "input": text,
                "voice_id": voice.unwrap_or(&self.config.voice),
                "response_format": "pcm",
                "stream": true,
            });
            if let Some(n) = self.config.expressiveness {
                body["expressiveness"] = json!(n);
            }
            let response = self
                .http
                .post(&self.rest)
                .await?
                .json(&body)
                .send()
                .await?
                .error_for_status()?;
            let render = Render {
                response,
                buffer: vec![],
                carry: vec![],
            };
            Ok::<_, ChannelError>(stream::try_unfold(render, Render::next))
        })
        .try_flatten()
        .boxed();
        finish_audio(audio, 24000)
    }
}
struct Render {
    response: reqwest::Response,
    buffer: Vec<u8>,
    carry: Vec<u8>,
}
impl Render {
    async fn next(mut self) -> Result<Option<(AudioChunk, Self)>> {
        loop {
            if self.buffer.len() > 8 * 1024 * 1024 {
                return Err("oversized Voxtral speech event".into());
            }
            let Some(i) = self.buffer.iter().position(|b| *b == b'\n') else {
                let part = self
                    .response
                    .chunk()
                    .await?
                    .ok_or("truncated Voxtral speech stream")?;
                self.buffer.extend_from_slice(&part);
                continue;
            };
            let line: Vec<_> = self.buffer.drain(..=i).collect();
            let Some(data) = line.strip_prefix(b"data:") else {
                continue;
            };
            let event: Value = serde_json::from_slice(data)?;
            if event["type"] == "error" || event["object"] == "error" {
                return Err("Voxtral synthesis failed".into());
            }
            if event["type"] == "speech.audio.done" {
                if !self.carry.is_empty() {
                    return Err("partial Voxtral sample".into());
                }
                return Ok(None);
            }
            if event["type"] != "speech.audio.delta" {
                continue;
            }
            self.carry.extend(
                STANDARD.decode(
                    event["audio_data"]
                        .as_str()
                        .ok_or("missing Voxtral audio")?,
                )?,
            );
            let mut pcm = Vec::new();
            let complete = self.carry.len() / 4 * 4;
            for bytes in self.carry.as_chunks::<4>().0 {
                let sample = f32::from_le_bytes(*bytes);
                if !sample.is_finite() {
                    return Err("invalid float sample".into());
                }
                #[expect(clippy::cast_possible_truncation, reason = "clipped signed PCM16")]
                let scaled = (sample.clamp(-1.0, 1.0) * 32767.0) as i16;
                pcm.extend(scaled.to_le_bytes());
            }
            self.carry.drain(..complete);
            if !pcm.is_empty() {
                let chunk = AudioChunk {
                    sample_rate: 24000,
                    ..AudioChunk::new(pcm.into())
                };
                return Ok(Some((chunk, self)));
            }
        }
    }
}

#[cfg(test)]
mod tests;

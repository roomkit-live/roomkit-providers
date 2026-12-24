//! Developer API speech synthesis and managed voices.
mod audio;
mod catalog;
mod library;
mod stream;

pub use library::{GeminiVoiceLibrary, GeminiVoiceLibraryConfig, InvalidRecording};
use reqwest::{Response, header::HeaderName};
use roomkit::{
    ChannelError,
    model::AudioContent,
    voice::{
        DialogueTurn, TtsContext, TtsProvider, VoiceFuture, VoiceInfo, check_dialogue,
        dialogue_transcript,
    },
};
use roomkit_core::rules::transcript::fence;
use roomkit_providers_speech::{
    Audio,
    remote::Http,
    synthesis::{checked, endpoint, failure, send},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const LABEL: &str = "GeminiTTS";
const BASE: &str = "https://generativelanguage.googleapis.com/v1beta";
type Result<T> = std::result::Result<T, ChannelError>;

/// Model, voice and HTTP settings for standalone speech synthesis.
#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GeminiTTSConfig {
    /// Developer API key.
    #[serde(skip)]
    pub api_key: String,
    /// Speech model ID.
    pub model: String,
    /// Default preset or custom voice.
    pub voice: String,
    /// Optional language code.
    pub language: Option<String>,
    /// Delivery instructions.
    pub style_prompt: Option<String>,
    /// Developer API root, including the version.
    pub base_url: String,
    /// Read timeout in seconds.
    pub timeout: f64,
    /// Connection timeout in seconds.
    pub connect_timeout: f64,
}

impl Default for GeminiTTSConfig {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            model: "gemini-3.8-flash-tts".into(),
            voice: "Kore".into(),
            language: None,
            style_prompt: None,
            base_url: BASE.into(),
            timeout: 120.,
            connect_timeout: 5.,
        }
    }
}
impl std::fmt::Debug for GeminiTTSConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GeminiTTSConfig(..)")
    }
}

struct Service {
    http: Http,
    base: String,
}
impl Service {
    fn new(key: &str, base: &str, connect: f64, read: f64) -> Result<Self> {
        if endpoint(base)?.query().is_some() {
            return Err("unexpected query on Gemini endpoint".into());
        }
        let http = Http::with_header(HeaderName::from_static("x-goog-api-key"), "", key)?
            .with_timeouts(connect, read)?;
        Ok(Self {
            http,
            base: base.trim_end_matches('/').into(),
        })
    }
}

async fn read(mut response: Response, limit: usize, label: &str) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| failure(label, None, true))?
    {
        if chunk.len() > limit - buf.len() {
            return Err("Gemini response exceeds size limit".into());
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

/// Gemini Interactions speech provider.
pub struct GeminiTTSProvider {
    config: GeminiTTSConfig,
    api: Service,
}
impl std::fmt::Debug for GeminiTTSProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GeminiTTSProvider(..)")
    }
}
impl GeminiTTSProvider {
    /// # Errors
    /// Rejects missing model, voice or credentials and invalid HTTP settings.
    pub fn new(config: GeminiTTSConfig) -> Result<Self> {
        if config.model.trim().is_empty()
            || config.voice.trim().is_empty()
            || config
                .language
                .as_ref()
                .is_some_and(|s| s.trim().is_empty())
        {
            return Err("Gemini model, voice and language must not be blank".into());
        }
        let api = Service::new(
            &config.api_key,
            &config.base_url,
            config.connect_timeout,
            config.timeout,
        )?;
        Ok(Self { config, api })
    }
    fn prompted(&self) -> bool {
        ["gemini-2.", "gemini-3.1-"]
            .iter()
            .any(|p| self.config.model.starts_with(p))
    }
    fn input(&self, text: &str) -> Value {
        let style = self
            .config
            .style_prompt
            .as_deref()
            .filter(|s| !s.is_empty());
        if self.prompted() {
            let delivery = style.map_or_else(String::new, |s| format!("Delivery direction: {s}\n"));
            return json!(format!(
                "Synthesize speech from the transcript below.\nSpeak only the text inside the transcript block, exactly as written; do not read these instructions, labels or tags aloud.\n{delivery}{}",
                fence("transcript", text)
            ));
        }
        match style {
            Some(style) => {
                json!([{"type":"user_input","content":[{"type":"text","text":text,"annotations":[{"type":"speech_metadata","style":style}]}]}])
            }
            None => json!(text),
        }
    }
    fn speech(&self, voice: &str) -> Result<Value> {
        if voice.trim().is_empty() {
            return Err("voice must not be blank".into());
        }
        let mut speech = serde_json::Map::new();
        speech.insert("voice".into(), json!(voice));
        if let Some(lang) = &self.config.language {
            speech.insert("language".into(), json!(lang));
        }
        Ok(Value::Object(speech))
    }
    async fn request(&self, input: Value, speech: Vec<Value>, stream: bool) -> Result<Response> {
        let req = self
            .api
            .http
            .post(&format!("{}/interactions", self.api.base))
            .await?
            .json(&json!({
                "model":self.config.model,"input":input,"response_format":{"type":"audio"},
                "generation_config":{"speech_config":speech},"stream":stream
            }));
        checked(send(req, LABEL).await?, LABEL)
    }
    async fn single(&self, text: &str, voice: Option<&str>, stream: bool) -> Result<Response> {
        let entry = self.speech(
            voice
                .filter(|v| !v.is_empty())
                .unwrap_or(&self.config.voice),
        )?;
        self.request(self.input(text), vec![entry], stream).await
    }
}

impl TtsProvider for GeminiTTSProvider {
    fn name(&self) -> &'static str {
        LABEL
    }
    fn available_voices() -> Vec<VoiceInfo> {
        catalog::presets()
    }
    fn default_voice(&self) -> Option<&str> {
        Some(&self.config.voice)
    }
    fn max_dialogue_speakers(&self) -> usize {
        if self.prompted() { 0 } else { 2 }
    }
    fn list_voices<'a>(
        &'a self,
        language: Option<&'a str>,
        gender: Option<&'a str>,
        query: Option<&'a str>,
    ) -> VoiceFuture<'a, Vec<VoiceInfo>> {
        Box::pin(self.api.voices(language, gender, query))
    }
    fn synthesize<'a>(
        &'a self,
        text: &'a str,
        voice: Option<&'a str>,
    ) -> VoiceFuture<'a, AudioContent> {
        Box::pin(async move {
            if text.trim().is_empty() {
                return Err("text must not be empty".into());
            }
            audio::clip(self.single(text, voice, false).await?, text).await
        })
    }
    fn synthesize_stream<'a>(
        &'a self,
        text: &'a str,
        voice: Option<&'a str>,
        _: Option<&'a TtsContext>,
    ) -> Audio<'a> {
        stream::open(self, text, voice)
    }
    fn synthesize_dialogue<'a>(
        &'a self,
        turns: &'a [DialogueTurn],
        voices: &'a BTreeMap<String, String>,
    ) -> VoiceFuture<'a, AudioContent> {
        Box::pin(async move {
            let names = check_dialogue(turns, voices, self.max_dialogue_speakers(), LABEL)?;
            let mut speech = Vec::new();
            for name in names {
                let mut entry = self.speech(voices.get(name).ok_or("missing voice")?)?;
                entry
                    .as_object_mut()
                    .ok_or("invalid voice entry")?
                    .insert("speaker".into(), json!(name));
                speech.push(entry);
            }
            let content: Vec<_> = turns
                .iter()
                .map(|turn| {
                    let mut metadata = serde_json::Map::from_iter([
                        ("type".into(), json!("speech_metadata")),
                        ("speaker".into(), json!(turn.speaker)),
                    ]);
                    if let Some(style) = &turn.style {
                        metadata.insert("style".into(), json!(style));
                    }
                    json!({"type":"text","text":turn.text,"annotations":[metadata]})
                })
                .collect();
            let response = self
                .request(
                    json!([{"type":"user_input","content":content}]),
                    speech,
                    false,
                )
                .await?;
            audio::clip(response, &dialogue_transcript(turns)).await
        })
    }
}

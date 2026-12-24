//! Vui hosted by Fluxions. Short identifiers follow the deployed checkpoint.
use futures_util::{StreamExt, TryStreamExt, stream};
use roomkit::{
    ChannelError,
    model::AudioContent,
    voice::{TtsContext, TtsProvider, VoiceFuture, VoiceInfo, filter_voices},
};
use roomkit_providers_speech::{
    Audio, collect_wav_bounded, finish_audio,
    remote::Http,
    synthesis::{catalog, checked, endpoint, pcm, send},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashSet, sync::Arc};
use tokio::sync::Mutex;

const RATE: u32 = 24000;
const NAME: &str = "FluxionsTTS";
type Result<T> = std::result::Result<T, ChannelError>;

/// Settings for the hosted Vui service.
#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FluxionsTTSConfig {
    /// Authorization token, sent without a scheme.
    #[serde(skip)]
    pub api_key: String,
    /// Short name or full hosted voice ID.
    pub voice: String,
    /// Optional sampling temperature.
    pub temperature: Option<f64>,
    /// Optional maximum duration in seconds.
    pub max_secs: Option<f64>,
    /// Ask the server to check each chunk before returning it.
    pub verify_chunks: bool,
    /// HTTPS service root.
    pub base_url: String,
    /// Read timeout in seconds.
    pub timeout: f64,
    /// TCP connection budget in seconds.
    pub connect_timeout: f64,
}
impl Default for FluxionsTTSConfig {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            voice: "maeve".into(),
            temperature: None,
            max_secs: None,
            verify_chunks: false,
            base_url: "https://api.fluxions.ai".into(),
            timeout: 60.,
            connect_timeout: 5.,
        }
    }
}
impl FluxionsTTSConfig {
    /// Authenticate with an API key.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            ..Self::default()
        }
    }
    fn body(&self, text: &str, id: &str) -> Value {
        let mut value = serde_json::Map::from_iter([
            ("input".into(), json!(text)),
            ("voice".into(), json!(id)),
            ("response_format".into(), json!("pcm")),
        ]);
        if let Some(n) = self.temperature {
            value.insert("temperature".into(), json!(n));
        }
        if let Some(n) = self.max_secs {
            value.insert("max_secs".into(), json!(n));
        }
        if self.verify_chunks {
            value.insert("verify_chunks".into(), json!(true));
        }
        Value::Object(value)
    }
}

#[derive(Deserialize)]
struct Listing {
    voices: Vec<Entry>,
}
#[derive(Deserialize)]
struct Entry {
    voice_id: String,
    id: Option<String>,
    name: Option<String>,
    gender: Option<String>,
    accent: Option<String>,
    description: Option<String>,
    style: Option<String>,
    #[serde(default)]
    hidden: bool,
}
impl Entry {
    fn info(&self) -> VoiceInfo {
        let id = self
            .id
            .as_ref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.voice_id);
        let mut info = VoiceInfo::new(id);
        info.name = Some(
            self.name
                .as_ref()
                .filter(|s| !s.is_empty())
                .unwrap_or(id)
                .clone(),
        );
        info.gender.clone_from(&self.gender);
        info.accent.clone_from(&self.accent);
        info.description.clone_from(&self.description);
        if let Some(style) = self.style.as_ref().filter(|s| !s.is_empty()) {
            info.attributes.insert("style".into(), style.clone());
        }
        info
    }
}

/// Streams 24 kHz mono PCM16 and caches both account and hosted voice IDs.
pub struct FluxionsTTSProvider {
    config: FluxionsTTSConfig,
    http: Http,
    voices: Mutex<Option<Arc<Vec<Entry>>>>,
}

impl FluxionsTTSProvider {
    /// # Errors
    /// Rejects invalid credentials, endpoints, sampling options or timeouts.
    pub fn new(mut config: FluxionsTTSConfig) -> Result<Self> {
        let url = endpoint(&config.base_url)?;
        if url.query().is_some()
            || config.voice.trim().is_empty()
            || config.temperature.is_some_and(|v| !v.is_finite())
            || config.max_secs.is_some_and(|v| !v.is_finite() || v <= 0.)
        {
            return Err("invalid Fluxions speech configuration".into());
        }
        url.as_str()
            .trim_end_matches('/')
            .clone_into(&mut config.base_url);
        let http = Http::new("", &std::mem::take(&mut config.api_key))?
            .with_timeouts(config.connect_timeout, config.timeout)?;
        Ok(Self {
            config,
            http,
            voices: Mutex::new(None),
        })
    }
    async fn entries(&self, path: &str) -> Result<Vec<Entry>> {
        let req = self
            .http
            .get(&format!("{}{path}", self.config.base_url))
            .await?;
        let listing: Listing = serde_json::from_value(catalog(req, NAME).await?)
            .map_err(|_| "invalid Fluxions voice list")?;
        Ok(listing.voices)
    }
    async fn voices(&self, stale: Option<&Arc<Vec<Entry>>>) -> Result<Arc<Vec<Entry>>> {
        let mut cache = self.voices.lock().await;
        if let Some(loaded) = &*cache
            && stale.is_none_or(|old| !Arc::ptr_eq(loaded, old))
        {
            return Ok(Arc::clone(loaded));
        }
        let mut voices = self.entries("/vui/voices").await?;
        let mine = self.entries("/vui/v1/voices/mine").await?;
        let mut ids = HashSet::new();
        voices.extend(mine);
        voices.retain(|v| ids.insert(v.voice_id.clone()));
        let result = Arc::new(voices);
        *cache = Some(Arc::clone(&result));
        Ok(result)
    }
    async fn render(&self, text: &str, voice: Option<&str>) -> Result<Audio<'static>> {
        if text.trim().is_empty() {
            return Ok(stream::empty().boxed());
        }
        let name = voice
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.config.voice);
        let url = format!("{}/vui/v1/tts?stream=1", self.config.base_url);
        let mut stale = None;
        loop {
            let voices = self.voices(stale.as_ref()).await?;
            let id = voices
                .iter()
                .find(|v| v.id.as_deref() == Some(name) || v.voice_id == name)
                .map_or(name, |v| v.voice_id.as_str());
            let request = self
                .http
                .post(&url)
                .await?
                .json(&self.config.body(text, id));
            let response = send(request, NAME).await?;
            if response.status().as_u16() == 404 && stale.is_none() {
                stale = Some(voices);
                continue;
            }
            return Ok(pcm(checked(response, NAME)?, RATE, NAME));
        }
    }
}

impl TtsProvider for FluxionsTTSProvider {
    fn name(&self) -> &'static str {
        NAME
    }
    fn default_voice(&self) -> Option<&str> {
        Some(&self.config.voice)
    }
    fn warmup(&self) -> VoiceFuture<'_, ()> {
        Box::pin(async move { self.voices(None).await.map(|_| ()) })
    }
    fn list_voices<'a>(
        &'a self,
        language: Option<&'a str>,
        gender: Option<&'a str>,
        query: Option<&'a str>,
    ) -> VoiceFuture<'a, Vec<VoiceInfo>> {
        Box::pin(async move {
            let entries = self.voices(None).await?;
            let voices = entries
                .iter()
                .filter(|v| !v.hidden)
                .map(Entry::info)
                .collect();
            Ok(filter_voices(voices, language, gender, query))
        })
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
        _: Option<&'a TtsContext>,
    ) -> Audio<'a> {
        finish_audio(
            stream::once(self.render(text, voice)).try_flatten().boxed(),
            RATE,
        )
    }
}

impl std::fmt::Debug for FluxionsTTSConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FluxionsTTSConfig").finish_non_exhaustive()
    }
}

impl std::fmt::Debug for FluxionsTTSProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FluxionsTTSProvider")
            .finish_non_exhaustive()
    }
}

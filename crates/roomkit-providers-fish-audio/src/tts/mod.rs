//! Standalone Fish Audio TTS. The realtime speech-to-speech API is independent.
mod live;
mod text;
mod voices;

use futures_util::{StreamExt, TryStreamExt, stream};
use roomkit::{
    ChannelError,
    model::AudioContent,
    voice::{
        DialogueTurn, TtsContext, TtsProvider, VoiceFuture, VoiceInfo, check_dialogue,
        dialogue_transcript,
    },
};
use roomkit_providers_client::realtime::websocket_url;
use roomkit_providers_speech::{
    Audio, collect_wav,
    duplex::Text,
    finish_audio,
    remote::Http,
    synthesis::{checked, endpoint, pcm, send},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Duration};

const LABEL: &str = "FishAudioTTS";
type Result<T> = std::result::Result<T, ChannelError>;

/// Complete-file and live text synthesis settings.
#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FishAudioTTSConfig {
    /// Secret bearer credential.
    #[serde(skip)]
    pub api_key: String,
    /// Explicit model name. Unknown IDs may be billed at another rate.
    pub model: String,
    /// Optional reference ID from the voice catalogue.
    pub voice: Option<String>,
    /// Interpret bracketed directions.
    pub expressive: bool,
    /// Mono PCM sample rate.
    pub sample_rate: u32,
    /// low, balanced or normal.
    pub latency: String,
    /// Optional speaking speed.
    pub speed: Option<f64>,
    /// HTTPS endpoint.
    pub base_url: String,
    /// Secure live endpoint.
    pub ws_url: String,
    /// Response timeout in seconds.
    pub timeout: f64,
    /// Connection timeout in seconds.
    pub connect_timeout: f64,
}

impl Default for FishAudioTTSConfig {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            model: "drama-3".into(),
            voice: None,
            expressive: false,
            sample_rate: 24000,
            latency: "balanced".into(),
            speed: None,
            base_url: "https://api.fish.audio".into(),
            ws_url: "wss://api.fish.audio/v1/tts/live".into(),
            timeout: 60.,
            connect_timeout: 5.,
        }
    }
}

/// Fish Audio HTTP renders and live `MessagePack` speech streams.
pub struct FishAudioTTSProvider {
    config: FishAudioTTSConfig,
    http: Http,
    rules: text::Rules,
    connect: Duration,
    timeout: Duration,
}

impl FishAudioTTSProvider {
    /// # Errors
    /// Invalid settings, credentials or insecure non-loopback endpoints.
    pub fn new(config: FishAudioTTSConfig) -> Result<Self> {
        if !matches!(
            config.model.as_str(),
            "drama-3" | "s2.1-pro" | "s2.1-pro-free" | "s2-pro"
        ) {
            return Err("unknown Fish Audio model".into());
        }
        if !matches!(config.sample_rate, 8000 | 16000 | 24000 | 32000 | 44100)
            || !matches!(config.latency.as_str(), "low" | "balanced" | "normal")
            || config.speed.is_some_and(|v| !(0.5..=2.).contains(&v))
        {
            return Err("invalid Fish Audio rate, latency or speed".into());
        }
        if endpoint(&config.base_url)?.query().is_some()
            || websocket_url(&config.ws_url, LABEL)?.fragment().is_some()
        {
            return Err("invalid Fish Audio endpoint".into());
        }
        Ok(Self {
            http: Http::new("Bearer", &config.api_key)?
                .with_timeouts(config.connect_timeout, config.timeout)?,
            rules: text::Rules::new(config.expressive)?,
            connect: Duration::try_from_secs_f64(config.connect_timeout)?,
            timeout: Duration::try_from_secs_f64(config.timeout)?,
            config,
        })
    }

    fn request(&self, text: &str, reference: Value) -> Value {
        let mut body = serde_json::Map::from_iter([
            ("text".into(), json!(text)),
            ("format".into(), json!("pcm")),
            ("sample_rate".into(), json!(self.config.sample_rate)),
            ("latency".into(), json!(self.config.latency)),
        ]);
        if !reference.is_null() {
            body.insert("reference_id".into(), reference);
        }
        if let Some(speed) = self.config.speed {
            body.insert("prosody".into(), json!({"speed":speed}));
        }
        Value::Object(body)
    }

    fn render(&self, body: Value) -> Audio<'_> {
        let rate = self.config.sample_rate;
        let stream = stream::once(async move {
            let url = format!("{}/v1/tts", self.config.base_url.trim_end_matches('/'));
            let request = self
                .http
                .post(&url)
                .await?
                .header("model", &self.config.model)
                .header("user-agent", "roomkit")
                .json(&body);
            Ok::<_, ChannelError>(pcm(
                checked(send(request, LABEL).await?, LABEL)?,
                rate,
                LABEL,
            ))
        })
        .try_flatten()
        .boxed();
        finish_audio(stream, rate)
    }
}

impl TtsProvider for FishAudioTTSProvider {
    fn name(&self) -> &'static str {
        LABEL
    }
    fn default_voice(&self) -> Option<&str> {
        self.config.voice.as_deref()
    }
    fn max_dialogue_speakers(&self) -> usize {
        4
    }
    fn supports_streaming_input(&self) -> bool {
        true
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
        let prepared = self.rules.prepare(text);
        if !self.rules.words(&prepared) {
            return finish_audio(stream::empty().boxed(), self.config.sample_rate);
        }
        self.render(self.request(
            &prepared,
            json!(voice.filter(|s| !s.is_empty()).or(self.default_voice())),
        ))
    }
    fn synthesize_dialogue<'a>(
        &'a self,
        turns: &'a [DialogueTurn],
        voices: &'a BTreeMap<String, String>,
    ) -> VoiceFuture<'a, AudioContent> {
        Box::pin(async move {
            let names = check_dialogue(turns, voices, self.max_dialogue_speakers(), LABEL)?;
            let text = self.rules.script(turns, &names)?;
            let references: Vec<_> = names.iter().filter_map(|&name| voices.get(name)).collect();
            collect_wav(
                self.render(self.request(&text, json!(references))),
                &dialogue_transcript(turns),
            )
            .await
        })
    }
    fn synthesize_stream_input<'a>(
        &'a self,
        text: Text<'a>,
        voice: Option<&'a str>,
        _: Option<&'a TtsContext>,
    ) -> Audio<'a> {
        self.live(
            text,
            voice.filter(|s| !s.is_empty()).or(self.default_voice()),
        )
    }
    fn list_voices<'a>(
        &'a self,
        language: Option<&'a str>,
        gender: Option<&'a str>,
        query: Option<&'a str>,
    ) -> VoiceFuture<'a, Vec<VoiceInfo>> {
        Box::pin(self.catalogue(language, gender, query))
    }
}

impl std::fmt::Debug for FishAudioTTSConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FishAudioTTSConfig")
            .field("sample_rate", &self.sample_rate)
            .finish_non_exhaustive()
    }
}
impl std::fmt::Debug for FishAudioTTSProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FishAudioTTSProvider")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

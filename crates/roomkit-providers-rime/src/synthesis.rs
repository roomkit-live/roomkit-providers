//! One JSON WebSocket per synthesis, including streamed text.
mod catalog;
use crate::Result;
use futures_util::{StreamExt, TryStreamExt, stream};
use roomkit::{
    model::AudioContent,
    voice::{TtsContext, TtsProvider, VoiceFuture, VoiceInfo, filter_voices},
};
use roomkit_providers_client::realtime::{send, websocket_url};
use roomkit_providers_speech::{
    Audio, collect_wav_bounded,
    duplex::{self, Protocol, Text},
    finish_audio,
    remote::Http,
    synthesis::failure,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::{
    sync::watch,
    time::{Instant, timeout, timeout_at},
};
use uuid::Uuid;
const NAME: &str = "RimeTTS";

/// Settings for the Coda and Mist v3 speech services.
#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RimeTTSConfig {
    /// Bearer credential.
    #[serde(skip)]
    pub api_key: String,
    /// Either coda or mistv3.
    pub model: String,
    /// Default speaker.
    pub voice_id: String,
    /// Language supported by the chosen voice.
    pub language: String,
    /// Mono PCM16 sample rate.
    pub sample_rate: u32,
    /// Values below one speed up speech.
    pub time_scale_factor: f64,
    /// Entire turn budget including input.
    pub timeout_s: f64,
    /// Connection and ready acknowledgement budget.
    pub connect_timeout_s: f64,
    /// Optional private service endpoint.
    pub websocket_url: Option<String>,
}

impl std::fmt::Debug for RimeTTSConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RimeTTSConfig")
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}

impl Default for RimeTTSConfig {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            model: "coda".into(),
            voice_id: "astra".into(),
            language: "en".into(),
            sample_rate: 16000,
            time_scale_factor: 1.,
            timeout_s: 60.,
            connect_timeout_s: 10.,
            websocket_url: None,
        }
    }
}

impl RimeTTSConfig {
    /// Configure Coda with an API credential.
    pub fn new(key: impl Into<String>) -> Self {
        Self {
            api_key: key.into(),
            ..Self::default()
        }
    }
    fn endpoint(&self) -> Result<&str> {
        let default = match self.model.as_str() {
            "coda" => "wss://coda.api.rime.ai/ws",
            "mistv3" => "wss://mist.api.rime.ai/ws",
            _ => return Err("invalid Rime speech model".into()),
        };
        let url = self.websocket_url.as_deref().unwrap_or(default);
        if websocket_url(url, NAME)?.fragment().is_some() {
            return Err("invalid Rime WebSocket URL".into());
        }
        Ok(url)
    }
}

struct Context(String);
impl Protocol for Context {
    const LABEL: &'static str = NAME;
    fn input(&self, text: Option<String>) -> Value {
        match text {
            Some(text) => json!({"contextId":self.0,"text":text}),
            None => json!({"contextId":self.0,"end":{}}),
        }
    }
    fn output<'a>(&self, event: &'a Value) -> Result<(Option<&'a str>, bool)> {
        if event.get("contextId").is_some_and(|id| id != &self.0) {
            return Ok((None, false));
        }
        check(event)?;
        if event.get("cancelled").is_some() {
            return Err("Rime synthesis cancelled".into());
        }
        let audio = event
            .get("audio")
            .map(|v| v.as_str().ok_or("invalid Rime audio"))
            .transpose()?;
        Ok((audio, event.get("done").is_some()))
    }
}

fn check(event: &Value) -> Result<()> {
    if let Some(error) = event.get("error") {
        return Err(failure(
            NAME,
            None,
            matches!(
                error["kind"].as_str(),
                Some("unavailable" | "timeout" | "internal") | None
            ),
        ));
    }
    Ok(())
}

/// Streams speech and cancels all its active calls on close.
#[derive(Debug)]
pub struct RimeTTSProvider {
    config: RimeTTSConfig,
    catalogue: Http,
    stop: watch::Sender<bool>,
}

impl RimeTTSProvider {
    /// # Errors
    /// Refuses unsupported formats, models and unsafe endpoints.
    pub fn new(config: RimeTTSConfig) -> Result<Self> {
        config.endpoint()?;
        if config.voice_id.trim().is_empty()
            || config.language.trim().is_empty()
            || !matches!(config.sample_rate, 8000 | 16000 | 24000 | 48000)
            || !(0.4..=2.5).contains(&config.time_scale_factor)
            || ![config.timeout_s, config.connect_timeout_s]
                .iter()
                .all(|v| (1e-9..=f64::from(u32::MAX)).contains(v))
        {
            return Err("invalid Rime speech settings".into());
        }
        let catalogue = Http::new("Bearer", &config.api_key)?
            .with_timeouts(config.connect_timeout_s, config.connect_timeout_s)?;
        Ok(Self {
            config,
            catalogue,
            stop: watch::channel(false).0,
        })
    }
    /// The starter voice supported by both models.
    #[must_use]
    pub fn available_voices() -> Vec<VoiceInfo> {
        let mut info = VoiceInfo::new("astra");
        info.name = Some("Astra".into());
        info.language = Some("en".into());
        info.gender = Some("female".into());
        vec![info]
    }
    async fn open<'a>(
        &self,
        text: Option<&str>,
        source: Option<Text<'a>>,
        voice: Option<&str>,
    ) -> Result<Audio<'a>> {
        let cfg = &self.config;
        let budget = Duration::from_secs_f64(cfg.connect_timeout_s);
        let mut socket = duplex::connect(
            cfg.endpoint()?,
            &cfg.api_key,
            Some("rime.v1.json"),
            NAME,
            budget,
        )
        .await?;
        let ready = timeout(budget, duplex::receive(&mut socket, NAME))
            .await
            .map_err(|_| failure(NAME, None, true))??;
        check(&ready)?;
        if ready.pointer("/ready/protocol").and_then(Value::as_u64) != Some(1) {
            return Err("Rime expected protocol 1".into());
        }
        let context = Context(Uuid::new_v4().simple().to_string());
        let mut start = json!({"speaker":voice.unwrap_or(&cfg.voice_id),"language":cfg.language,
            "audioParameters":{"audioFormat":"audio/pcm","samplingRate":cfg.sample_rate,"timeScaleFactor":cfg.time_scale_factor}});
        if let Some(text) = text {
            start
                .as_object_mut()
                .ok_or("invalid start")?
                .insert("text".into(), text.into());
        } else {
            start.as_object_mut().ok_or("invalid start")?.insert(
                "splitStrategy".into(),
                "SPLIT_STRATEGY_ACCUMULATE_SENTENCE".into(),
            );
        }
        send(&mut socket, &json!({"contextId":context.0,"start":start}))
            .await
            .map_err(|_| failure(NAME, None, true))?;
        Ok(duplex::exchange(
            socket,
            source,
            context,
            cfg.sample_rate,
            "pcm_s16le",
        ))
    }
    fn render<'a>(
        &'a self,
        text: Option<&'a str>,
        source: Option<Text<'a>>,
        voice: Option<&'a str>,
    ) -> Audio<'a> {
        let rate = self.config.sample_rate;
        if text.is_some_and(|s| s.trim().is_empty()) {
            return finish_audio(stream::empty().boxed(), rate);
        }
        let deadline = Instant::now() + Duration::from_secs_f64(self.config.timeout_s);
        let frames = stream::once(self.open(text, source, voice))
            .try_flatten()
            .boxed();
        let state = (frames, self.stop.subscribe());
        let limited = stream::try_unfold(state, move |(mut audio, mut stop)| async move {
            tokio::select! {
                _=stop.changed()=>Err("Rime synthesis cancelled".into()),
                next=timeout_at(deadline,audio.try_next())=>{
                    let frame=next.map_err(|_|failure(NAME,None,true))??;
                    Ok(frame.map(|f|(f,(audio,stop))))
                }
            }
        });
        finish_audio(limited.boxed(), rate)
    }
}

impl TtsProvider for RimeTTSProvider {
    fn name(&self) -> &'static str {
        NAME
    }
    fn default_voice(&self) -> Option<&str> {
        Some(&self.config.voice_id)
    }
    fn supports_streaming_input(&self) -> bool {
        true
    }
    fn list_voices<'a>(
        &'a self,
        language: Option<&'a str>,
        gender: Option<&'a str>,
        query: Option<&'a str>,
    ) -> VoiceFuture<'a, Vec<VoiceInfo>> {
        Box::pin(async move {
            let voices = catalog::list(&self.catalogue, &self.config.model).await?;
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
        self.render(Some(text), None, voice)
    }
    fn synthesize_stream_input<'a>(
        &'a self,
        text: Text<'a>,
        voice: Option<&'a str>,
        _: Option<&'a TtsContext>,
    ) -> Audio<'a> {
        self.render(None, Some(text), voice)
    }
    fn close(&self) -> VoiceFuture<'_> {
        Box::pin(async {
            self.stop.send_replace(true);
            Ok(())
        })
    }
}

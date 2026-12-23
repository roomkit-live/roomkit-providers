//! Mistral file recognition and realtime speech streams.
use super::{
    Audio, Result, Results, SttAudio, SttProvider, TranscriptionResult, VoiceFuture,
    VoxtralSTTConfig, audio, live, transcript,
};
use reqwest::{Url, multipart::Form};
use roomkit_providers_speech::remote::Http;
use std::time::Duration;

/// Voxtral transcription of recordings and realtime microphone streams.
pub struct VoxtralSTTProvider {
    pub(super) config: VoxtralSTTConfig,
    http: Http,
    pub(super) rest: String,
    pub(super) ws: String,
}

impl std::fmt::Debug for VoxtralSTTProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoxtralSTTProvider")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl VoxtralSTTProvider {
    /// # Errors
    /// Rejects invalid credentials, incompatible recognition settings and malformed endpoints.
    pub fn new(mut config: VoxtralSTTConfig) -> Result<Self> {
        config.validate()?;
        let base = config.base_url.trim_end_matches('/');
        let rest = format!("{base}/v1/audio/transcriptions");
        let api = Url::parse(&rest)?;
        if !matches!(api.scheme(), "http" | "https")
            || api.query().is_some()
            || api.fragment().is_some()
        {
            return Err("invalid Voxtral base URL".into());
        }
        let mut ws = Url::parse(
            &config
                .realtime_url
                .clone()
                .unwrap_or_else(|| format!("{rest}/realtime")),
        )?;
        let scheme = match ws.scheme() {
            "http" | "ws" => "ws",
            "https" | "wss" => "wss",
            _ => return Err("invalid Voxtral realtime URL".into()),
        };
        ws.set_scheme(scheme)
            .map_err(|()| "invalid Voxtral realtime URL")?;
        ws.set_fragment(None);
        Ok(Self {
            http: Http::new("Bearer", &config.key)?
                .with_connect_timeout(Duration::from_secs_f64(config.connect_timeout)),
            config,
            rest,
            ws: ws.into(),
        })
    }

    fn form(&self, audio: SttAudio, language: Option<&str>) -> Result<Form> {
        let cfg = &self.config;
        let mut form = Form::new().text("model", cfg.model.clone());
        if let Some(hint) = cfg.language(language)? {
            form = form.text("language", hint);
        } else {
            for candidate in &cfg.languages {
                form = form.text("languages", candidate.clone());
            }
        }
        for term in &cfg.context_bias {
            form = form.text("context_bias", term.clone());
        }
        if cfg.diarize {
            form = form
                .text("diarize", "true")
                .text("timestamp_granularities", "segment");
            if !cfg.speaker_references.is_empty() {
                form = form.text("speaker_references", serde_json::to_string(&cfg.clips())?);
            }
        }
        audio::upload(form, audio)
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
    fn supports_diarization(&self) -> bool {
        self.config.diarize
    }
    fn keeps_stream_across_turns(&self) -> bool {
        self.config.turn_detection.is_some()
    }
    fn transcribe<'a>(
        &'a self,
        audio: SttAudio,
        language: Option<&'a str>,
    ) -> VoiceFuture<'a, TranscriptionResult> {
        Box::pin(async move {
            let form = self.form(audio, language)?;
            let response = self
                .http
                .post(&self.rest)
                .await?
                .multipart(form)
                .timeout(Duration::from_secs_f64(self.config.timeout))
                .send()
                .await
                .map_err(reqwest::Error::without_url)?;
            let reply = super::failure::reply(response).await?;
            transcript::recording(&reply, self.config.diarize)
        })
    }
    fn transcribe_stream<'a>(&'a self, audio: Audio<'a>, language: Option<&'a str>) -> Results<'a> {
        live::recognize(self, audio, language)
    }
}

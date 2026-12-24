//! Voice management. The sample and consent recordings live only for one request.
use super::{BASE, Result, Service, audio, catalog, checked, read, send};
use base64::{Engine, engine::general_purpose::STANDARD};
use roomkit::{
    model::AudioContent,
    voice::{
        CustomVoice, DesignVoiceOptions, VoiceConsentError, VoiceFuture, VoiceLibrary,
        VoiceLibraryAudio,
    },
};
use roomkit_core::rules::transcript::parse_data_uri;
use serde::Deserialize;
use serde_json::{Value, json};

const LABEL: &str = "GeminiVoiceLibrary";

/// Settings for the account that owns the managed voices.
#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GeminiVoiceLibraryConfig {
    /// Developer API key.
    #[serde(skip)]
    pub api_key: String,
    /// Developer API root including its version.
    pub base_url: String,
    /// Read timeout in seconds.
    pub timeout: f64,
    /// Connection timeout in seconds.
    pub connect_timeout: f64,
}
impl Default for GeminiVoiceLibraryConfig {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            base_url: BASE.into(),
            timeout: 120.,
            connect_timeout: 5.,
        }
    }
}
impl std::fmt::Debug for GeminiVoiceLibraryConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GeminiVoiceLibraryConfig(..)")
    }
}

/// Stored voice design, replication with recorded consent and voice management.
pub struct GeminiVoiceLibrary(Service);
impl std::fmt::Debug for GeminiVoiceLibrary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GeminiVoiceLibrary(..)")
    }
}
impl GeminiVoiceLibrary {
    /// # Errors
    /// Returns an error for invalid credentials, timeouts or endpoint.
    pub fn new(config: &GeminiVoiceLibraryConfig) -> Result<Self> {
        Service::new(
            &config.api_key,
            &config.base_url,
            config.connect_timeout,
            config.timeout,
        )
        .map(Self)
    }
    async fn create(&self, mut voice: Value, opts: DesignVoiceOptions) -> Result<CustomVoice> {
        if let Some(name) = opts.name.filter(|s| !s.is_empty()) {
            voice
                .as_object_mut()
                .ok_or("invalid voice request")?
                .insert("display_name".into(), json!(name));
        }
        let req = self
            .0
            .http
            .post(&format!("{}/voices", self.0.base))
            .await?
            .json(&json!({"voice":voice,"store":opts.store}));
        let response = send(req, LABEL).await?;
        if voice.get("type").and_then(Value::as_str) == Some("replicated")
            && !response.status().is_success()
        {
            let code = response.status().as_u16();
            let detail = read(response, 1024 * 1024, LABEL).await?;
            if String::from_utf8_lossy(&detail).contains("Consent flow failed") {
                return Err(VoiceConsentError.into());
            }
            return Err(roomkit_providers_speech::synthesis::failure(
                LABEL,
                Some(code),
                code == 429 || code >= 500,
            ));
        }
        custom(checked(response, LABEL)?).await
    }
    fn url(&self, id: &str) -> Result<String> {
        if id.trim().is_empty() || matches!(id, "." | "..") {
            return Err("invalid Gemini voice ID".into());
        }
        let mut url = roomkit_providers_speech::synthesis::endpoint(&self.0.base)?;
        url.path_segments_mut()
            .map_err(|()| "invalid Gemini root")?
            .push("voices")
            .push(id);
        Ok(url.into())
    }
}

impl VoiceLibrary for GeminiVoiceLibrary {
    fn name(&self) -> &'static str {
        LABEL
    }
    fn supports_design(&self) -> bool {
        true
    }
    fn supports_replication(&self) -> bool {
        true
    }
    fn design_voice<'a>(
        &'a self,
        description: &'a str,
        opts: DesignVoiceOptions,
    ) -> VoiceFuture<'a, CustomVoice> {
        Box::pin(async move {
            if description.trim().is_empty() {
                return Err("description must not be empty".into());
            }
            if !opts.store {
                return Err("Gemini design requires store=True".into());
            }
            self.create(
                json!({"type":"prompted","prompted":{"input":description}}),
                opts,
            )
            .await
        })
    }
    fn replicate_voice<'a>(
        &'a self,
        sample: VoiceLibraryAudio<'a>,
        consent: VoiceLibraryAudio<'a>,
        opts: DesignVoiceOptions,
    ) -> VoiceFuture<'a, CustomVoice> {
        Box::pin(async move {
            let source = recording(sample, "sample").await?;
            let proof = recording(consent, "consent").await?;
            self.create(json!({"type":"replicated","replicated":{"source_audio":source,"consent_audio":proof}}),opts).await
        })
    }
    fn get_voice<'a>(&'a self, id: &'a str) -> VoiceFuture<'a, Option<CustomVoice>> {
        Box::pin(async move {
            let response = send(self.0.http.get(&self.url(id)?).await?, LABEL).await?;
            if response.status() == 404 {
                return Ok(None);
            }
            custom(checked(response, LABEL)?).await.map(Some)
        })
    }
    fn delete_voice<'a>(&'a self, id: &'a str) -> VoiceFuture<'a> {
        Box::pin(async move {
            let response = send(self.0.http.delete(&self.url(id)?).await?, LABEL).await?;
            if response.status() != 404 {
                checked(response, LABEL)?;
            }
            Ok(())
        })
    }
}

async fn recording(input: VoiceLibraryAudio<'_>, label: &'static str) -> Result<Value> {
    let owned;
    let bytes = match input {
        VoiceLibraryAudio::Bytes(data) => data,
        VoiceLibraryAudio::Path(path) => {
            owned = tokio::fs::read(path).await?;
            &owned
        }
        VoiceLibraryAudio::Content(content) => {
            owned = parse_data_uri(&content.url, None)
                .map_err(|_| "invalid voice data URL")?
                .1;
            &owned
        }
    };
    if !matches!(audio::wav_format(bytes), Ok((audio::RATE, 1, _))) {
        return Err(InvalidRecording(label).into());
    }
    Ok(json!({"data":STANDARD.encode(bytes),"mime_type":"audio/wav"}))
}

async fn custom(response: reqwest::Response) -> Result<CustomVoice> {
    let row: Value = serde_json::from_slice(&read(response, 32 * 1024 * 1024, LABEL).await?)
        .map_err(|_| "invalid Gemini voice")?;
    let row = &row;
    let stored = row["id"].as_str().is_some_and(|s| !s.is_empty());
    let mut result = CustomVoice::new(catalog::info(row)?, stored);
    result.expires_at = row["expire_time"].as_str().map(str::parse).transpose()?;
    let sample = &row["sample_audio"];
    if let Some(data) = sample["data"].as_str().filter(|s| !s.is_empty()) {
        let mime = sample["mime_type"].as_str().unwrap_or("audio/wav");
        if !mime.starts_with("audio/") || mime.contains(',') {
            return Err("invalid Gemini preview type".into());
        }
        STANDARD
            .decode(data)
            .map_err(|_| "invalid Gemini preview data")?;
        let mut audio = AudioContent::new(format!("data:{mime};base64,{data}"))?;
        audio.mime_type = mime.into();
        result.sample = Some(audio);
    }
    Ok(result)
}

/// The sample or consent recording cannot be submitted for replication.
#[derive(Debug)]
pub struct InvalidRecording(&'static str);
impl std::fmt::Display for InvalidRecording {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} must be a 16-bit 24000 Hz mono WAV", self.0)
    }
}
impl std::error::Error for InvalidRecording {}

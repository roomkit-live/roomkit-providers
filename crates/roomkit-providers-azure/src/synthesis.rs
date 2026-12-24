//! Stream raw mono PCM16 directly from the Azure Speech SSML endpoint.
mod ssml;
use crate::Result;
use futures_util::{StreamExt, TryStreamExt, stream};
use roomkit::{
    model::AudioContent,
    voice::{TtsContext, TtsProvider, VoiceFuture},
};
use roomkit_providers_speech::{
    Audio, collect_wav_bounded, finish_audio,
    remote::Http,
    synthesis::{checked, endpoint, pcm, send},
};
use serde::Deserialize;

/// Select exactly one region or custom endpoint.
#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AzureSpeechTTSConfig {
    /// Speech subscription key.
    #[serde(skip)]
    pub api_key: String,
    /// Azure deployment region.
    pub region: Option<String>,
    /// Complete URL of a custom speech endpoint.
    pub endpoint: Option<String>,
    /// Name of a MAI or Neural voice.
    pub voice: String,
    /// Language tag, inferred from the voice if omitted.
    pub language: Option<String>,
    /// Voice-specific SSML style.
    pub style: Option<String>,
    /// SSML prosody rate.
    pub rate: Option<String>,
    /// Output frequency in Hz.
    pub sample_rate: u32,
    /// Read timeout in seconds.
    pub timeout: f64,
    /// Connection timeout in seconds.
    pub connect_timeout: f64,
}

impl Default for AzureSpeechTTSConfig {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            region: None,
            endpoint: None,
            voice: "en-US-Harper:MAI-Voice-2.1-Flash".into(),
            language: None,
            style: None,
            rate: None,
            sample_rate: 24000,
            timeout: 30.0,
            connect_timeout: 5.0,
        }
    }
}

impl AzureSpeechTTSConfig {
    /// Configure a regional Azure Speech deployment.
    pub fn new(api_key: impl Into<String>, region: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            region: Some(region.into()),
            ..Self::default()
        }
    }
    fn url(&self) -> Result<String> {
        match (&self.region, &self.endpoint) {
            (Some(region), None)
                if !region.is_empty()
                    && region
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()) =>
            {
                Ok(format!(
                    "https://{region}.tts.speech.microsoft.com/cognitiveservices/v1"
                ))
            }
            (None, Some(url)) => Ok(endpoint(url)?.into()),
            _ => Err("set exactly one valid region or endpoint".into()),
        }
    }
}

/// Synthesize independent utterances with MAI or Azure Neural voices.
pub struct AzureSpeechTTSProvider {
    config: AzureSpeechTTSConfig,
    http: Http,
    url: String,
    format: &'static str,
}

impl AzureSpeechTTSProvider {
    /// # Errors
    /// Refuse invalid SSML settings, credentials and insecure endpoints.
    pub fn new(mut config: AzureSpeechTTSConfig) -> Result<Self> {
        let url = config.url()?;
        let format = ssml::format(config.sample_rate)?;
        ssml::language(&config.voice, config.language.as_deref())?;
        if config.rate.as_deref().is_some_and(|r| !ssml::rate(r)) {
            return Err("invalid SSML rate".into());
        }
        let http = Http::with_header(
            "ocp-apim-subscription-key".parse()?,
            "",
            &std::mem::take(&mut config.api_key),
        )?
        .with_timeouts(config.connect_timeout, config.timeout)?;
        Ok(Self {
            config,
            http,
            url,
            format,
        })
    }

    async fn render(&self, text: &str, voice: Option<&str>) -> Result<Audio<'static>> {
        let voice = voice
            .filter(|v| !v.is_empty())
            .unwrap_or(&self.config.voice);
        let Some(body) = ssml::render(&self.config, voice, text)? else {
            return Ok(stream::empty().boxed());
        };
        let request = self
            .http
            .post(&self.url)
            .await?
            .header("User-Agent", "roomkit")
            .header("Content-Type", "application/ssml+xml")
            .header("X-Microsoft-OutputFormat", self.format)
            .body(body);
        let response = checked(send(request, self.name()).await?, self.name())?;
        Ok(pcm(response, self.config.sample_rate, "AzureSpeechTTS"))
    }
}
impl TtsProvider for AzureSpeechTTSProvider {
    fn name(&self) -> &'static str {
        "AzureSpeechTTS"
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
        _: Option<&'a TtsContext>,
    ) -> Audio<'a> {
        let frames = stream::once(self.render(text, voice)).try_flatten().boxed();
        finish_audio(frames, self.config.sample_rate)
    }
}

impl std::fmt::Debug for AzureSpeechTTSConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AzureSpeechTTSConfig")
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for AzureSpeechTTSProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AzureSpeechTTSProvider")
            .finish_non_exhaustive()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn regional_defaults_and_ssml_rates() {
        let cfg = AzureSpeechTTSConfig::new("", "westus");
        assert_eq!(
            cfg.url().ok().as_deref(),
            Some("https://westus.tts.speech.microsoft.com/cognitiveservices/v1")
        );
        for rate in ["0.5", "+12.8%", "default", "x-fast", "-5%"] {
            assert!(ssml::rate(rate));
        }
        for rate in ["", "20", "+20", "1000%", "1.2.3", "fast\">"] {
            assert!(!ssml::rate(rate));
        }
        for hz in [8000, 16000, 22050, 24000, 44100, 48000] {
            assert!(ssml::format(hz).is_ok());
        }
    }
}

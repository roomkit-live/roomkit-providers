//! Inworld STT 1.5 over REST and bidirectional WebSocket.
#![expect(
    clippy::indexing_slicing,
    reason = "serde_json reads missing keys as null and writes target locally constructed objects"
)]
use base64::{Engine, engine::general_purpose::STANDARD};
use roomkit::{
    ChannelError,
    voice::{AudioChunk, SttAudio, SttProvider, TranscriptionResult, VoiceFuture},
};
use roomkit_providers_client::realtime::{Socket, dial, send};
use roomkit_providers_speech::{
    Audio,
    remote::{self, Http, Results, Wire},
};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

type Result<T> = std::result::Result<T, ChannelError>;

/// Pass the portal's already encoded credential without a Basic prefix.
#[derive(Clone, serde::Deserialize)]
#[serde(default)]
pub struct InworldSTTConfig {
    /// Portal credential, already encoded.
    pub api_key: String,
    /// Hosted recognition model.
    pub model: String,
    /// Optional ISO or BCP-47 hint.
    pub language: Option<String>,
    /// Custom vocabulary, up to 100 phrases.
    pub prompts: Vec<String>,
    /// Override the service threshold from 0 to 1.
    pub end_of_turn_confidence_threshold: Option<f64>,
}
impl Default for InworldSTTConfig {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            model: "inworld/inworld-stt-1.5".into(),
            language: None,
            prompts: vec![],
            end_of_turn_confidence_threshold: None,
        }
    }
}
impl InworldSTTConfig {
    /// Select Inworld STT 1.5 with server turn detection.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            ..Self::default()
        }
    }
}
impl std::fmt::Debug for InworldSTTConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InworldSTTConfig")
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}
/// A recognizer with independent continuous streams.
#[derive(Debug)]
pub struct InworldSTTProvider {
    config: InworldSTTConfig,
    http: Http,
    rest: String,
    ws: String,
}
impl InworldSTTProvider {
    /// # Errors
    /// Rejects invalid credentials, threshold or vocabulary before connecting.
    pub fn new(config: InworldSTTConfig) -> Result<Self> {
        if config.model.trim().is_empty()
            || config.prompts.len() > 100
            || config
                .end_of_turn_confidence_threshold
                .is_some_and(|n| !(0.0..=1.0).contains(&n))
        {
            return Err("invalid Inworld STT settings".into());
        }
        Ok(Self {
            http: Http::new("Basic", &config.api_key)?,
            config,
            rest: "https://api.inworld.ai/stt/v1/transcribe".into(),
            ws: "wss://api.inworld.ai/stt/v1/transcribe:streamBidirectional".into(),
        })
    }
    fn settings(&self, rate: u32, language: Option<&str>) -> Value {
        let mut v = json!({"modelId":self.config.model,"audioEncoding":"LINEAR16","sampleRateHertz":rate,"numberOfChannels":1});
        if let Some(lang) = language.or(self.config.language.as_deref()) {
            v["language"] = json!(lang);
        }
        if !self.config.prompts.is_empty() {
            v["prompts"] = json!(self.config.prompts);
        }
        v
    }
}
impl SttProvider for InworldSTTProvider {
    fn name(&self) -> &'static str {
        "InworldSTT"
    }
    fn supports_streaming(&self) -> bool {
        true
    }
    fn supports_speech_end(&self) -> bool {
        true
    }
    fn supports_language_override(&self) -> bool {
        true
    }
    fn keeps_stream_across_turns(&self) -> bool {
        true
    }
    fn transcribe<'a>(
        &'a self,
        audio: SttAudio,
        language: Option<&'a str>,
    ) -> VoiceFuture<'a, TranscriptionResult> {
        Box::pin(async move {
            let c = remote::samples(audio)?;
            if c.data.len() > 16 * 1024 * 1024 {
                return Err("use streaming for audio over 16 MiB".into());
            }
            let body = json!({"transcribeConfig":self.settings(c.sample_rate,language),"audioData":{"content":STANDARD.encode(c.data)}});
            let reply: Value = self
                .http
                .post(&self.rest)
                .await?
                .json(&body)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            read(&reply["transcription"], true)
        })
    }
    fn transcribe_stream<'a>(&'a self, audio: Audio<'a>, language: Option<&'a str>) -> Results<'a> {
        remote::recognize(
            audio,
            Session {
                provider: self,
                language,
            },
        )
    }
}
fn read(data: &Value, finalized: bool) -> Result<TranscriptionResult> {
    let mut r = TranscriptionResult::new(
        data["transcript"]
            .as_str()
            .ok_or("missing Inworld transcript")?,
    );
    r.is_final = finalized;
    r.is_speech_end = finalized;
    Ok(r)
}
struct Session<'a> {
    provider: &'a InworldSTTProvider,
    language: Option<&'a str>,
}
impl Wire for Session<'_> {
    async fn open(&self, rate: u32) -> Result<Socket> {
        let p = self.provider;
        let mut cfg = p.settings(rate, self.language);
        if let Some(t) = p.config.end_of_turn_confidence_threshold {
            cfg["endOfTurnConfidenceThreshold"] = json!(t);
        }
        let mut ws = dial(
            &p.ws,
            "authorization",
            &format!("Basic {}", p.config.api_key),
            "Inworld",
        )
        .await?;
        send(
            &mut ws,
            &json!({"transcribeConfig":cfg,"audioProtocol":"BINARY"}),
        )
        .await?;
        Ok(ws)
    }
    fn audio(&self, c: AudioChunk) -> Message {
        Message::Binary(c.data)
    }
    fn finish(&self) -> Value {
        json!({"closeStream":{}})
    }
    fn close_completes(&self) -> bool {
        true
    }
    fn receive(&mut self, msg: &Value) -> Result<(Option<TranscriptionResult>, bool)> {
        if msg.get("error").is_some() {
            return Err("Inworld rejected the transcription".into());
        }
        let r = &msg["result"];
        let item = if let Some(t) = r.get("transcription") {
            Some(read(t, t["isFinal"].as_bool().unwrap_or(false))?)
        } else if r.get("speechStarted").is_some() {
            let mut start = TranscriptionResult::new("");
            start.is_speech_start = true;
            start.is_final = false;
            Some(start)
        } else {
            None
        };
        Ok((item, false))
    }
}

#[cfg(test)]
mod tests;

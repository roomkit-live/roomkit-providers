//! Keep both directions live until the microphone ends, then drain late words.
use super::{GeminiTranscribeConfig, Result, config, failed, invalid, transport};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{
    StreamExt, TryStreamExt,
    stream::{self, BoxStream},
};
use roomkit::voice::{AudioChunk, SttAudio, SttProvider, TranscriptionResult, VoiceFuture};
use roomkit_providers_client::realtime::{Socket, UpgradeRefusal, dial, send, websocket_url};
use roomkit_providers_speech::Audio;
use serde_json::{Value, json};
use std::{collections::VecDeque, time::Duration};
use tokio::{sync::watch, time::timeout};
use tokio_tungstenite::tungstenite::Message;

/// The Gemini Live recognizer. A stream owns a single socket.
pub struct GeminiTranscribeProvider {
    cfg: GeminiTranscribeConfig,
    stop: watch::Sender<bool>,
}
impl GeminiTranscribeProvider {
    /// # Errors
    /// Rejects malformed credentials, endpoints, modes and timeouts.
    pub fn new(mut cfg: GeminiTranscribeConfig) -> Result<Self> {
        config::validate(
            &cfg.api_key,
            &cfg.model,
            &cfg.mode,
            &cfg.custom_vocabulary,
            cfg.connect_timeout,
            cfg.timeout,
        )?;
        cfg.base_url = websocket_url(&cfg.base_url, "Gemini Transcribe")?.to_string();
        cfg.mode.make_ascii_uppercase();
        Ok(Self {
            cfg,
            stop: watch::channel(false).0,
        })
    }
}
fn setup(cfg: &GeminiTranscribeConfig, language: Option<&str>) -> Value {
    let mut settings = serde_json::Map::new();
    settings.insert("mode".into(), json!(cfg.mode));
    if let Some(hint) = language {
        settings.insert("languageCodes".into(), json!([hint]));
    } else if !cfg.language_codes.is_empty() {
        settings.insert("languageCodes".into(), json!(cfg.language_codes));
    }
    if !cfg.custom_vocabulary.is_empty() {
        settings.insert("customVocabulary".into(), json!(cfg.custom_vocabulary));
    }
    json!({"setup":{
        "model":format!("models/{}",cfg.model),
        "generationConfig":{"responseModalities":["TEXT"]},
        "inputAudioTranscription":settings
    }})
}

fn parse(message: Message) -> Result<Option<Value>> {
    match message {
        Message::Text(_) | Message::Binary(_) => {}
        Message::Close(_) => return Err(transport(())),
        Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => return Ok(None),
    }
    let value: Value = serde_json::from_slice(&message.into_data())
        .map_err(|_| failed("invalid Gemini Live response", None))?;
    if let Some(error) = value.get("error") {
        let code = error["code"].as_u64().and_then(|n| u16::try_from(n).ok());
        return Err(failed("Gemini Live rejected transcription", code));
    }
    Ok(Some(value))
}
async fn open(cfg: &GeminiTranscribeConfig, language: Option<&str>) -> Result<Socket> {
    let dial = dial(
        &cfg.base_url,
        crate::endpoint::KEY_HEADER,
        &cfg.api_key,
        "Gemini Transcribe",
    );
    let mut socket = timeout(Duration::from_secs_f64(cfg.connect_timeout), dial)
        .await
        .map_err(transport)?
        .map_err(|error| {
            error.downcast_ref::<UpgradeRefusal>().map_or_else(
                || transport(()),
                |e| failed("Gemini Live handshake refused", Some(e.status.as_u16())),
            )
        })?;
    timeout(cfg.budget(), async {
        send(&mut socket, &setup(cfg, language))
            .await
            .map_err(transport)?;
        while let Some(message) = socket.next().await {
            if parse(message.map_err(transport)?)?
                .is_some_and(|v| v.get("setupComplete").is_some_and(Value::is_object))
            {
                return Ok(socket);
            }
        }
        Err(transport(()))
    })
    .await
    .map_err(transport)?
}

struct Session<'a> {
    cfg: &'a GeminiTranscribeConfig,
    audio: Audio<'a>,
    stop: watch::Receiver<bool>,
    socket: Socket,
    ended: bool,
    done: bool,
    pending: VecDeque<TranscriptionResult>,
}
impl Session<'_> {
    async fn input(&mut self, chunk: Option<AudioChunk>) -> Result<()> {
        self.ended = chunk.as_ref().is_none_or(|c| c.is_final);
        if let Some(chunk) = chunk.filter(|c| !c.data.is_empty()) {
            validate(&chunk)?;
            let size = usize::try_from(chunk.sample_rate)?.clamp(1, 16000) * 2;
            for pcm in chunk.data.chunks(size) {
                let audio = json!({"mimeType":format!("audio/pcm;rate={}",chunk.sample_rate),"data":STANDARD.encode(pcm)});
                self.write(json!({"realtimeInput":{"audio":audio}})).await?;
            }
        }
        if self.ended {
            self.write(json!({"realtimeInput":{"audioStreamEnd":true}}))
                .await?;
        }
        Ok(())
    }
    async fn write(&mut self, event: Value) -> Result<()> {
        timeout(self.cfg.budget(), send(&mut self.socket, &event))
            .await
            .map_err(transport)?
            .map_err(transport)
    }
    fn content(&mut self, value: &Value) {
        for (key, is_final) in [
            ("interimInputTranscription", false),
            ("inputTranscription", true),
        ] {
            if let Some(text) = value
                .get(key)
                .and_then(|t| t.get("text"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                let mut result = TranscriptionResult::new(text);
                result.is_final = is_final;
                self.pending.push_back(result);
            }
        }
        self.done =
            self.ended && (value["turnComplete"] == true || value["generationComplete"] == true);
    }
    async fn next(mut self) -> Result<Option<(TranscriptionResult, Self)>> {
        loop {
            if let Some(result) = self.pending.pop_front() {
                return Ok(Some((result, self)));
            }
            if self.done {
                return Ok(None);
            }
            tokio::select! {
                _ = self.stop.changed() => return Err(failed("Gemini Transcribe closed", None)),
                chunk = self.audio.try_next(), if !self.ended => self.input(chunk?).await?,
                // Silence produces no response. Bound the wait only after audioStreamEnd.
                () = tokio::time::sleep(self.cfg.budget().min(Duration::from_secs(2))), if self.ended => return Ok(None),
                msg = self.socket.next() => {
                    let message = msg.ok_or_else(||transport(()))?.map_err(transport)?;
                    if self.ended && matches!(&message, Message::Close(Some(frame)) if u16::from(frame.code) == 1000) {
                        return Ok(None);
                    }
                    if let Some(value) = parse(message)? && let Some(content) = value.get("serverContent") {
                        self.content(content);
                    }
                }
            }
        }
    }
}

fn validate(chunk: &AudioChunk) -> Result<()> {
    if chunk.channels != 1
        || chunk.sample_rate == 0
        || !chunk.data.len().is_multiple_of(2)
        || !matches!(chunk.format.as_str(), "pcm" | "pcm_s16le")
    {
        return Err(invalid("Gemini Live requires mono PCM16"));
    }
    Ok(())
}

impl SttProvider for GeminiTranscribeProvider {
    fn name(&self) -> &'static str {
        "GeminiTranscribe"
    }
    fn supports_streaming(&self) -> bool {
        true
    }
    fn supports_language_override(&self) -> bool {
        true
    }
    fn transcribe_stream<'a>(
        &'a self,
        audio: Audio<'a>,
        language: Option<&'a str>,
    ) -> BoxStream<'a, Result<TranscriptionResult>> {
        let mut stop = self.stop.subscribe();
        stream::once(async move {
            if *stop.borrow() {
                return Err(failed("Gemini Transcribe closed", None));
            }
            let socket = tokio::select! {
                _ = stop.changed() => return Err(failed("Gemini Transcribe closed", None)),
                opened = open(&self.cfg, language) => opened?,
            };
            let session = Session {
                cfg: &self.cfg,
                audio,
                stop,
                socket,
                ended: false,
                done: false,
                pending: VecDeque::new(),
            };
            Ok(stream::try_unfold(session, Session::next))
        })
        .try_flatten()
        .boxed()
    }
    fn transcribe<'a>(
        &'a self,
        audio: SttAudio,
        language: Option<&'a str>,
    ) -> VoiceFuture<'a, TranscriptionResult> {
        Box::pin(async move {
            let chunk = match audio {
                SttAudio::Chunk(c) => c,
                SttAudio::Frame(f) if f.sample_width == 2 => AudioChunk {
                    sample_rate: f.sample_rate,
                    channels: f.channels,
                    ..AudioChunk::new(f.data)
                },
                SttAudio::Content(_) | SttAudio::Frame(_) => {
                    return Err(invalid("Gemini Live requires PCM16"));
                }
            };
            validate(&chunk)?;
            if u64::try_from(chunk.data.len())? > 1200 * u64::from(chunk.sample_rate) {
                return Err(invalid("Gemini Live supports at most 10 minutes of audio"));
            }
            let mut stream = self.transcribe_stream(stream::iter([Ok(chunk)]).boxed(), language);
            let mut finals = Vec::new();
            while let Some(result) = stream.try_next().await? {
                if result.is_final {
                    if self.cfg.mode == "SMART" {
                        finals.clear();
                    }
                    finals.push(result.text);
                }
            }
            Ok(TranscriptionResult::new(finals.join(" ").trim()))
        })
    }
    fn close(&self) -> VoiceFuture<'_> {
        Box::pin(async {
            self.stop.send_replace(true);
            Ok(())
        })
    }
}

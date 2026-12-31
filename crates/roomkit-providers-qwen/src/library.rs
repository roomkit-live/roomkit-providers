//! Voices cloned from a recording, for synthesis and for live conversations.
use crate::{
    Result,
    service::{QwenAudioError, Service, refused, unreadable},
    stt::QwenAudioInputError,
    tts::catalog::{PATH, describe},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use roomkit::voice::{
    CustomVoice, DesignVoiceOptions, VoiceFuture, VoiceLibrary, VoiceLibraryAudio,
};
use roomkit_core::rules::transcript::parse_data_uri;
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::{Instant, sleep};

const NAME: &str = "QwenVoiceLibrary";
/// The service's bound on a request that carries its audio.
const INLINE_LIMIT: usize = 10_000_000;

/// Settings of the account that owns the voices.
#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct QwenVoiceLibraryConfig {
    /// `QwenCloud` API key, valid in one region.
    #[serde(skip)]
    pub api_key: String,
    /// `ap-southeast-1` or `cn-beijing`. A voice stays in its region.
    pub region: String,
    /// Service root in place of the region's, for a gateway or a test peer.
    pub base_url: Option<String>,
    /// The model that will speak with the voice: `qwen-audio-4-tts` or
    /// `qwen-audio-4-live`. No other model accepts it.
    pub target_model: String,
    /// Declare that the people whose voices you clone gave their consent
    /// outside of this library. The service has no check of its own, so
    /// cloning is refused without this declaration.
    pub consent_established: bool,
    /// How long to wait for the service's review of a new voice, in seconds.
    pub ready_timeout_s: f64,
    /// Longest silence of the service during a request, in seconds.
    pub timeout_s: f64,
    /// Budget for the connection, in seconds.
    pub connect_timeout_s: f64,
}

impl Default for QwenVoiceLibraryConfig {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            region: "ap-southeast-1".into(),
            base_url: None,
            target_model: "qwen-audio-4-tts".into(),
            consent_established: false,
            ready_timeout_s: 30.,
            timeout_s: 60.,
            connect_timeout_s: 10.,
        }
    }
}

impl std::fmt::Debug for QwenVoiceLibraryConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QwenVoiceLibraryConfig")
            .field("region", &self.region)
            .field("target_model", &self.target_model)
            .field("consent_established", &self.consent_established)
            .finish_non_exhaustive()
    }
}

impl QwenVoiceLibraryConfig {
    /// Manage the voices of Qwen Audio 4 TTS in Singapore, without cloning.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            ..Self::default()
        }
    }
}

/// Clones, finds and deletes the voices of an account.
#[derive(Debug)]
pub struct QwenVoiceLibrary {
    service: Service,
    model: String,
    consent_established: bool,
    patience: Duration,
}

impl QwenVoiceLibrary {
    /// # Errors
    /// Refuses invalid credentials, addresses and timeouts.
    pub fn new(config: &QwenVoiceLibraryConfig) -> Result<Self> {
        if config.target_model.trim().is_empty() {
            return Err("Qwen Audio requires the model that will use the voice".into());
        }
        let patience = Duration::try_from_secs_f64(config.ready_timeout_s)
            .ok()
            .filter(|wait| Instant::now().checked_add(*wait).is_some())
            .ok_or("invalid Qwen Audio voice timeout")?;
        Ok(Self {
            service: Service::new(
                NAME,
                &config.api_key,
                &config.region,
                config.base_url.as_deref(),
                config.connect_timeout_s,
                config.timeout_s,
            )?,
            model: config.target_model.clone(),
            consent_established: config.consent_established,
            patience,
        })
    }

    async fn ask(&self, mut input: Value, action: &str) -> Result<Value> {
        if let Some(input) = input.as_object_mut() {
            input.insert("action".into(), action.into());
        }
        let request = json!({"model": "voice-enrollment", "input": input});
        self.service.post(PATH, &request).await
    }

    /// The model and the review of a voice, or `None` for an unknown ID.
    async fn status(&self, id: &str) -> Result<Option<(String, String)>> {
        let answer = match self.ask(json!({"voice_id": id}), "query_voice").await {
            Err(error) if unknown(&error) => return Ok(None),
            answer => answer?,
        };
        let field = |name: &str| {
            let value = answer.pointer(name).and_then(Value::as_str);
            value.map(str::to_owned)
        };
        let status = field("/output/status").ok_or_else(|| unreadable(NAME))?;
        Ok(Some((
            field("/output/target_model").unwrap_or_else(|| self.model.clone()),
            status,
        )))
    }

    /// The voice once the service has reviewed it. A voice still under
    /// review after the wait is returned too: its ID is the only handle on it.
    async fn reviewed(&self, id: &str) -> Result<CustomVoice> {
        let end = Instant::now() + self.patience;
        let mut pause = Duration::from_millis(250);
        loop {
            let status = self.status(id).await.ok().flatten();
            let status = status.map_or("DEPLOYING".to_owned(), |(_, status)| status);
            if status == "UNDEPLOYED" {
                let code = Value::from("VoiceRejected");
                return Err(refused(NAME, &code, None));
            }
            if status == "OK" || Instant::now() + pause > end {
                return Ok(custom(id, &self.model, &status));
            }
            sleep(pause).await;
            pause = (pause * 2).min(Duration::from_secs(3));
        }
    }
}

impl VoiceLibrary for QwenVoiceLibrary {
    fn name(&self) -> &'static str {
        NAME
    }
    fn supports_replication(&self) -> bool {
        true
    }

    /// The service does not read the consent recording, so it is not sent.
    fn replicate_voice<'a>(
        &'a self,
        sample: VoiceLibraryAudio<'a>,
        _consent: VoiceLibraryAudio<'a>,
        options: DesignVoiceOptions,
    ) -> VoiceFuture<'a, CustomVoice> {
        Box::pin(async move {
            if !self.consent_established {
                return Err(QwenAudioInputError(
                    "Qwen does not verify consent. Set consent_established once the person whose voice you clone has given it.",
                )
                .into());
            }
            if !options.store {
                return Err(QwenAudioInputError(
                    "Qwen stores every cloned voice. Use store=true, then delete_voice.",
                )
                .into());
            }
            let name = options.name.as_deref().unwrap_or("roomkit");
            if !(1..=10).contains(&name.len()) || !name.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return Err(QwenAudioInputError(
                    "Qwen takes a voice name of 1 to 10 ASCII letters and digits",
                )
                .into());
            }
            let input = json!({
                "target_model": self.model,
                "prefix": name,
                "audio": recording(sample).await?,
            });
            let answer = self.ask(input, "create_voice").await?;
            let id = answer.pointer("/output/voice_id").and_then(Value::as_str);
            self.reviewed(id.ok_or_else(|| unreadable(NAME))?).await
        })
    }

    fn get_voice<'a>(&'a self, voice_id: &'a str) -> VoiceFuture<'a, Option<CustomVoice>> {
        Box::pin(async move {
            let found = self.status(voice_id).await?;
            Ok(found.map(|(model, status)| custom(voice_id, &model, &status)))
        })
    }

    fn delete_voice<'a>(&'a self, voice_id: &'a str) -> VoiceFuture<'a> {
        Box::pin(async move {
            match self
                .ask(json!({"voice_id": voice_id}), "delete_voice")
                .await
            {
                Err(error) if !unknown(&error) => Err(error),
                _ => Ok(()),
            }
        })
    }
}

fn unknown(error: &roomkit::ChannelError) -> bool {
    QwenAudioError::of(error).is_some_and(|error| {
        matches!(
            &*error.code,
            "BadRequest.ResourceNotExist" | "BadRequest.VoiceNotFound"
        )
    })
}

fn custom(id: &str, model: &str, status: &str) -> CustomVoice {
    let mut voice = describe(id, model);
    voice.attributes.insert("model".into(), model.into());
    voice.attributes.insert("status".into(), status.into());
    CustomVoice::new(voice, true)
}

/// The sample as a data URI. It lives only for the request.
async fn recording(sample: VoiceLibraryAudio<'_>) -> Result<String> {
    let owned;
    let bytes = match sample {
        VoiceLibraryAudio::Bytes(bytes) => bytes,
        VoiceLibraryAudio::Path(path) => {
            owned = tokio::fs::read(path).await?;
            &owned
        }
        VoiceLibraryAudio::Content(content) => {
            owned = parse_data_uri(&content.url, None)
                .map_err(|_| QwenAudioInputError("Qwen takes the voice sample as a data URI"))?
                .1;
            &owned
        }
    };
    let mime = if bytes.starts_with(b"RIFF") {
        "audio/wav"
    } else if bytes.get(4..8) == Some(b"ftyp") {
        "audio/mp4"
    } else if bytes.starts_with(b"ID3")
        || matches!(bytes, [0xff, second, ..] if second & 0xe0 == 0xe0)
    {
        "audio/mpeg"
    } else {
        return Err(QwenAudioInputError("Qwen takes a voice sample in WAV, MP3 or M4A").into());
    };
    if bytes.len() / 3 * 4 > INLINE_LIMIT {
        return Err(QwenAudioInputError("Qwen takes a voice sample of at most 7 MB").into());
    }
    Ok(format!("data:{mime};base64,{}", STANDARD.encode(bytes)))
}

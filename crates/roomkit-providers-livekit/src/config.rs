//! Credentials and media settings shared by the server and RTC clients.
use livekit_token::AccessToken;
use roomkit::{
    ChannelError, ConferenceAccess, ConferenceGrants,
    conference::BackendMintAccessOptions,
    model::{RoomId, Timestamp},
};
use serde_json::json;
use std::{
    fmt,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// `LiveKit` signalling, access and media settings.
#[derive(Clone)]
pub struct LiveKitConfig {
    /// Signalling URL supplied by the application.
    pub url: Option<String>,
    /// Server API key.
    pub api_key: Option<String>,
    /// Server signing secret.
    pub api_secret: Option<String>,
    /// Lifetime of each participant and bot token.
    pub access_ttl: Duration,
    /// Sample rate for incoming audio, in Hz.
    pub audio_sample_rate: u32,
    /// Decode incoming tracks to one or two channels.
    pub audio_channels: u16,
    /// Playout queue from 1 to 44,730 ms, rounded up to an RTC frame (10 ms).
    pub publish_queue_ms: u32,
    /// The server allows moderators to unmute tracks.
    pub remote_unmute: bool,
    /// The deployment has a SIP gateway.
    pub sip_gateway: bool,
    /// Key under which to nest `RoomKit`'s metadata in the room.
    pub room_metadata_key: String,
}

impl Default for LiveKitConfig {
    fn default() -> Self {
        Self {
            url: None,
            api_key: None,
            api_secret: None,
            access_ttl: Duration::from_mins(15),
            audio_sample_rate: 48_000,
            audio_channels: 1,
            publish_queue_ms: 300,
            remote_unmute: false,
            sip_gateway: false,
            room_metadata_key: "roomkit".into(),
        }
    }
}

impl fmt::Debug for LiveKitConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LiveKitConfig")
            .field("audio_sample_rate", &self.audio_sample_rate)
            .field("audio_channels", &self.audio_channels)
            .field("publish_queue_ms", &self.publish_queue_ms)
            .finish_non_exhaustive()
    }
}

pub(super) struct Server {
    pub url: String,
    key: String,
    secret: String,
    pub client: tokio::sync::Mutex<Option<reqwest::Client>>,
    pub config: LiveKitConfig,
}

fn setting(value: Option<String>, name: &'static str) -> Result<String, ChannelError> {
    value
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| format!("Missing LiveKit setting {name}").into())
}

pub(super) fn supported_rate(rate: u32) -> bool {
    matches!(rate, 8000 | 16000 | 24000 | 32000 | 44100 | 48000)
}

impl Server {
    pub(super) fn new(mut config: LiveKitConfig) -> Result<Self, ChannelError> {
        let url = setting(config.url.take(), "LIVEKIT_URL")?;
        let address = url::Url::parse(&url).map_err(|_| "Invalid LiveKit signalling URL")?;
        if !matches!(address.scheme(), "ws" | "wss")
            || !address.has_host()
            || !address.username().is_empty()
            || address.password().is_some()
            || address.query().is_some()
            || address.fragment().is_some()
        {
            return Err(
                "Use a ws:// or wss:// signalling URL without credentials or parameters".into(),
            );
        }
        let key = setting(config.api_key.take(), "LIVEKIT_API_KEY")?;
        let secret = setting(config.api_secret.take(), "LIVEKIT_API_SECRET")?;
        if !matches!(config.audio_channels, 1 | 2) || !supported_rate(config.audio_sample_rate) {
            return Err("Invalid LiveKit audio rate or channel count".into());
        }
        // libwebrtc multiplies milliseconds, sample rate and channels in u32.
        // Round down to the last safe 10 ms boundary for 48 kHz stereo.
        if config.publish_queue_ms == 0 || config.publish_queue_ms > 44_730 {
            return Err("LiveKit publish_queue_ms must be between 1 and 44730".into());
        }
        if config.access_ttl.as_secs() == 0
            || SystemTime::now().checked_add(config.access_ttl).is_none()
        {
            return Err("Invalid LiveKit access_ttl".into());
        }
        let client = tokio::sync::Mutex::default();
        Ok(Self {
            url: url.trim().into(),
            key,
            secret,
            client,
            config,
        })
    }

    pub(super) fn matches_room(&self, bot: &roomkit::BotSession, token: &str) -> bool {
        livekit_token::TokenVerifier::with_api_key(&self.key, &self.secret)
            .verify(token)
            .is_ok_and(|claims| {
                claims.sub == bot.identity && claims.video.room == bot.room_id.as_str()
            })
    }

    pub(super) fn signer(&self) -> AccessToken {
        AccessToken::with_api_key(&self.key, &self.secret)
    }

    pub(super) fn access(
        &self,
        room: &RoomId,
        identity: &str,
        grants: ConferenceGrants,
        options: BackendMintAccessOptions,
        data: bool,
    ) -> Result<ConferenceAccess, ChannelError> {
        let expiry = SystemTime::now()
            .duration_since(UNIX_EPOCH)?
            .checked_add(self.config.access_ttl)
            .ok_or("LiveKit token lifetime overflow")?;
        let expires = Timestamp::from_unix_millis(
            i64::try_from(expiry.as_secs())?
                .checked_mul(1000)
                .ok_or("LiveKit token lifetime overflow")?,
        )?;
        let mut token = self
            .signer()
            .with_identity(identity)
            .with_ttl(self.config.access_ttl)
            .with_grants(super::mapping::grants(room, grants, data));
        if let Some(name) = options.display_name {
            token = token.with_name(&name);
        }
        if let Some(attributes) = options.attributes {
            token = token.with_attributes(attributes);
        }
        let jwt = token
            .to_jwt()
            .map_err(|_| "LiveKit could not sign an access token")?;
        let mut access = ConferenceAccess::new(self.url.clone(), jwt);
        access.expires_at = Some(expires);
        access.provider_data.insert("room".into(), json!(room));
        access
            .provider_data
            .insert("identity".into(), json!(identity));
        Ok(access)
    }
}

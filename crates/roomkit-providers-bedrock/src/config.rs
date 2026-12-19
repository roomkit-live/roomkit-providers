use crate::Result;
use aws_sdk_bedrockruntime::config::{
    Builder, Config, Credentials, Region, StalledStreamProtectionConfig,
};

/// Explicit AWS credentials for one region. Temporary credentials require a session token.
#[derive(Clone)]
pub struct NovaSonicConfig {
    access_key_id: String,
    secret_access_key: String,
    /// An optional token issued with temporary AWS credentials.
    pub session_token: Option<String>,
    /// AWS region in which the model will process audio.
    pub region: String,
}

impl std::fmt::Debug for NovaSonicConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NovaSonicConfig")
            .field("region", &self.region)
            .finish_non_exhaustive()
    }
}

impl NovaSonicConfig {
    /// Select Nova 2.5 Sonic in us-east-1.
    pub fn new(access_key_id: impl Into<String>, secret_access_key: impl Into<String>) -> Self {
        Self {
            access_key_id: access_key_id.into(),
            secret_access_key: secret_access_key.into(),
            session_token: None,
            region: "us-east-1".into(),
        }
    }

    pub(super) fn into_sdk(self) -> Result<Config> {
        if self.access_key_id.trim().is_empty()
            || self.secret_access_key.trim().is_empty()
            || self
                .session_token
                .as_ref()
                .is_some_and(|s| s.trim().is_empty())
        {
            return Err("Nova Sonic requires AWS credentials".into());
        }
        if self.region.is_empty()
            || self.region.len() > 63
            || !self
                .region
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err("invalid Bedrock region".into());
        }
        let credentials = Credentials::new(
            self.access_key_id,
            self.secret_access_key,
            self.session_token,
            None,
            "roomkit",
        );
        Ok(Builder::new()
            .behavior_version_latest()
            // While the caller is speaking or thinking, Sonic may send no
            // response bytes. Keep stall detection on uploads only.
            .stalled_stream_protection(StalledStreamProtectionConfig::enabled()
                .download_enabled(false).build())
            .region(Region::new(self.region))
            .credentials_provider(credentials)
            .build())
    }
}

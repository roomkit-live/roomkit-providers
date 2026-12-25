//! Build a Nova Sonic provider for each caller. Credentials bypass JSON.
use crate::{
    realtime::{Factory, RealtimeVendor},
    sms_vendor::Keys,
};
use roomkit_providers_bedrock::{NovaSonicConfig, NovaSonicProvider};
use std::sync::Arc;

pub(super) struct Bedrock;

#[derive(serde::Deserialize)]
struct Config {
    region: String,
}

impl RealtimeVendor for Bedrock {
    type Provider = NovaSonicProvider;
    const NAME: &'static str = "bedrock";

    fn configure(json: &str, mut keys: Keys) -> Result<Factory<Self::Provider>, String> {
        let options: Config =
            serde_json::from_str(json).map_err(|_| "invalid Nova Sonic configuration")?;
        let mut config = NovaSonicConfig::new(
            keys.remove("access_key_id").flatten().unwrap_or_default(),
            keys.remove("secret_access_key")
                .flatten()
                .unwrap_or_default(),
        );
        config.session_token = keys.remove("session_token").flatten();
        config.region = options.region;
        Ok(Box::new(move || {
            Ok(Arc::new(NovaSonicProvider::new(config.clone())?))
        }))
    }
}

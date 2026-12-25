//! Meta Model API speech-to-speech factory. Keep the credential out of JSON.
use crate::{
    realtime::{Factory, RealtimeVendor},
    sms_vendor::Keys,
};
use roomkit_providers_meta::{MetaRealtimeConfig, MetaRealtimeProvider};
use std::sync::Arc;

pub(super) struct Meta;

impl RealtimeVendor for Meta {
    type Provider = MetaRealtimeProvider;
    const NAME: &'static str = "meta";

    fn configure(json: &str, mut keys: Keys) -> Result<Factory<Self::Provider>, String> {
        let mut config: MetaRealtimeConfig =
            serde_json::from_str(json).map_err(|_| "invalid Muse Realtime Voice configuration")?;
        config.api_key = keys.remove("api_key").flatten().unwrap_or_default();
        Ok(Box::new(move || {
            Ok(Arc::new(MetaRealtimeProvider::new(config.clone())?))
        }))
    }
}

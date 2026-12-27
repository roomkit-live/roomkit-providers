//! Create one Rime Prism connection per RoomKit voice session.
use crate::{
    realtime::{Factory, RealtimeVendor},
    sms_vendor::Keys,
};
use roomkit_providers_rime::{RimeRealtimeConfig, RimeRealtimeProvider};
use std::sync::Arc;

pub(super) struct Rime;

impl RealtimeVendor for Rime {
    type Provider = RimeRealtimeProvider;
    const CONCURRENT_TOOLS: bool = true;
    const NAME: &'static str = "rime";

    fn configure(json: &str, mut keys: Keys) -> Result<Factory<Self::Provider>, String> {
        let mut config: RimeRealtimeConfig =
            serde_json::from_str(json).map_err(|_| "invalid Rime Prism configuration")?;
        config.api_key = keys.remove("api_key").flatten().unwrap_or_default();
        Ok(Box::new(move || {
            Ok(Arc::new(Self::Provider::new(config.clone())?))
        }))
    }
}

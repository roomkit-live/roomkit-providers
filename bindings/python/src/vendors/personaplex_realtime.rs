//! Create one `PersonaPlex` voice connection per RoomKit voice session.
use crate::{
    realtime::{Factory, RealtimeVendor},
    sms_vendor::Keys,
};
use roomkit_providers_personaplex::{PersonaPlexConfig, PersonaPlexRealtimeProvider};
use std::sync::Arc;

pub(super) struct PersonaPlex;

impl RealtimeVendor for PersonaPlex {
    type Provider = PersonaPlexRealtimeProvider;
    const NAME: &'static str = "personaplex";
    const RAW_EVENTS: bool = true;

    fn configure(json: &str, _keys: Keys) -> Result<Factory<Self::Provider>, String> {
        let config: PersonaPlexConfig =
            serde_json::from_str(json).map_err(|_| "invalid PersonaPlex voice configuration")?;
        Ok(Box::new(move || {
            Ok(Arc::new(Self::Provider::new(config.clone())?))
        }))
    }
}

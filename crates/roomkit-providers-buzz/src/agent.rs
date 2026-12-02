//! The agent's identity and its two doors to the relay: buzzkit's
//! `BuzzClient`, which Python's source owns and its provider sends through.

use roomkit_ai::ProviderError;

use crate::BuzzConfig;
use crate::bridge::{Bridge, to_ws};
use crate::events::Signer;

/// What a relay source and the provider built over it share: the agent's
/// keys, the relay's HTTP bridge, and where its WebSocket is.
#[derive(Clone, Debug)]
pub(crate) struct Agent {
    pub(crate) signer: Signer,
    pub(crate) bridge: Bridge,
    /// The relay's WebSocket URL, buzzkit's `_to_ws`: what the AUTH names.
    pub(crate) ws_url: String,
    /// The owner's attestation the AUTH carries.
    pub(crate) auth_tag: Option<String>,
}

impl Agent {
    /// The agent `config` names.
    ///
    /// # Errors
    ///
    /// A secret key that is no key, in buzzkit's words; an HTTP client that
    /// cannot be built from the environment.
    pub(crate) fn new(config: &BuzzConfig) -> Result<Self, ProviderError> {
        let auth_tag = config.auth_tag.as_deref();
        let signer = Signer::new(&config.private_key, auth_tag).map_err(crate::refused)?;
        let bridge = Bridge::new(&config.relay_url, &config.private_key);
        let bridge = bridge.map_err(|failure| crate::unbuilt(&failure))?;
        Ok(Self {
            signer,
            bridge,
            ws_url: to_ws(&config.relay_url),
            auth_tag: config.auth_tag.clone(),
        })
    }
}

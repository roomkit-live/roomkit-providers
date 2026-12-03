//! What a Buzz agent is configured with: Python's `BuzzConfig`.

use std::fmt;

use roomkit_ai::ProviderError;

use crate::refused;
use crate::user_information::without_user_information;

/// The words of an owner that is no Nostr public key: Python's validator's.
const NOT_AN_OWNER: &str = "owner_pubkey must be a 64-character hex Nostr pubkey";

/// What a Buzz agent, its relay source and its provider, is configured
/// with: Python's `BuzzConfig`, the same names and the same defaults.
///
/// ```
/// use roomkit_providers_buzz::BuzzConfig;
///
/// let config = BuzzConfig {
///     leave_on_stop: true,
///     ..BuzzConfig::new("wss://relay.example", "nsec1...")
/// };
/// assert!(config.auto_join && config.announce_presence);
/// ```
#[derive(Clone, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Python's BuzzConfig: the same fields, each a switch of its own"
)]
pub struct BuzzConfig {
    /// The relay's URL, `wss://` or `https://` (`ws://`, `http://` for a
    /// local one): the WebSocket and the HTTP bridge are both reached
    /// through it.
    pub relay_url: String,
    /// The agent's Nostr secret key, `nsec…` or hex: it signs the agent's
    /// events and authenticates it to the relay (NIP-42, NIP-98). A
    /// secret, which no `Debug` form shows.
    pub private_key: String,
    /// Whether the agent's own events are left out of what the relay hands
    /// on, so that its messages do not come back in: `true` by default.
    pub ignore_own: bool,
    /// Whether the agent joins the channel as a bot (NIP-29, kind 9000) on
    /// each connection: `true` by default.
    pub auto_join: bool,
    /// Whether the agent announces itself online (kind 20001) on each
    /// connection and every 30 seconds after, and offline when it stops:
    /// `true` by default.
    pub announce_presence: bool,
    /// The owner's NIP-OA attestation, the JSON of an `["auth", <owner>,
    /// <conditions>, <signature>]` tag, which the AUTH carries: `None` by
    /// default.
    pub auth_tag: Option<String>,
    /// Whether the agent leaves the channel (NIP-29, kind 9022) when it
    /// stops: `false` by default, since an agent that left a private
    /// channel cannot join it again by itself.
    pub leave_on_stop: bool,
    /// The agent's owner, a public key in hex, for an agent without an
    /// attestation: the owner the attestation proves wins. `None` by
    /// default. Read in lowercase, its blanks at its ends left out, when
    /// the relay source is built, which refuses one that is no key.
    pub owner_pubkey: Option<String>,
    /// Whether the owner's control commands (`!shutdown`, `!cancel`,
    /// `!rotate`, mentioning the agent) are obeyed: `true` by default.
    /// Inert while no owner is known.
    pub obey_owner_commands: bool,
}

impl BuzzConfig {
    /// The configuration of the agent whose secret key is `private_key`, on
    /// the relay `relay_url`, with the defaults of the rest.
    pub fn new(relay_url: impl Into<String>, private_key: impl Into<String>) -> Self {
        Self {
            relay_url: relay_url.into(),
            private_key: private_key.into(),
            ignore_own: true,
            auto_join: true,
            announce_presence: true,
            auth_tag: None,
            leave_on_stop: false,
            owner_pubkey: None,
            obey_owner_commands: true,
        }
    }

    /// The configuration Buzz's launchers hand an agent in its environment:
    /// `BUZZ_PRIVATE_KEY` (or `NOSTR_PRIVATE_KEY`), `BUZZ_RELAY_URL` and,
    /// where it is set and not empty, `BUZZ_AUTH_TAG`; the defaults of the
    /// rest. Python's `from_env()`, whose `overrides` are a struct update
    /// of what it returns.
    ///
    /// # Errors
    ///
    /// A key or a relay that is not set, or set empty, in Python's words: no
    /// agent is built without an identity.
    pub fn from_env() -> Result<Self, ProviderError> {
        Self::from_variables(|name| std::env::var(name).ok())
    }

    /// As [`from_env`](Self::from_env), each variable read by `read`.
    fn from_variables(read: impl Fn(&str) -> Option<String>) -> Result<Self, ProviderError> {
        let set = |name: &str| read(name).filter(|value| !value.is_empty());
        let private_key = set("BUZZ_PRIVATE_KEY").or_else(|| set("NOSTR_PRIVATE_KEY"));
        let private_key = private_key.ok_or_else(|| {
            refused(
                "BUZZ_PRIVATE_KEY (or NOSTR_PRIVATE_KEY) is not set \u{2014} refusing to build \
                 an identityless agent",
            )
        })?;
        let relay_url =
            set("BUZZ_RELAY_URL").ok_or_else(|| refused("BUZZ_RELAY_URL is not set"))?;
        Ok(Self {
            auth_tag: set("BUZZ_AUTH_TAG"),
            ..Self::new(relay_url, private_key)
        })
    }

    /// The owner the configuration names, as Python's validator reads it:
    /// in lowercase, without the blanks at its ends.
    ///
    /// # Errors
    ///
    /// An owner that is no 64 hex digits, in Python's words.
    pub(crate) fn owner(&self) -> Result<Option<String>, ProviderError> {
        let Some(owner) = &self.owner_pubkey else {
            return Ok(None);
        };
        let owner = crate::json::python_strip(owner).to_lowercase();
        let hex = owner
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
        if owner.len() != 64 || !hex {
            return Err(refused(NOT_AN_OWNER));
        }
        Ok(Some(owner))
    }

    /// The configuration a recorded case writes: the keyword arguments of
    /// Python's, the defaults of the rest.
    #[cfg(test)]
    pub(crate) fn read(config: &serde_json::Value) -> Self {
        use serde_json::Value;
        let flag = |name: &str, default: bool| {
            config.get(name).and_then(Value::as_bool).unwrap_or(default)
        };
        let text = |name: &str| config.get(name).and_then(Value::as_str).map(str::to_owned);
        let defaults = Self::new(
            text("relay_url").unwrap_or_default(),
            text("private_key").unwrap_or_default(),
        );
        Self {
            ignore_own: flag("ignore_own", defaults.ignore_own),
            auto_join: flag("auto_join", defaults.auto_join),
            announce_presence: flag("announce_presence", defaults.announce_presence),
            auth_tag: text("auth_tag"),
            leave_on_stop: flag("leave_on_stop", defaults.leave_on_stop),
            owner_pubkey: text("owner_pubkey"),
            obey_owner_commands: flag("obey_owner_commands", defaults.obey_owner_commands),
            ..defaults
        }
    }
}

impl fmt::Debug for BuzzConfig {
    /// The configuration without its secret key.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BuzzConfig")
            .field("relay_url", &without_user_information(&self.relay_url))
            .field("private_key", &"<hidden>")
            .field("ignore_own", &self.ignore_own)
            .field("auto_join", &self.auto_join)
            .field("announce_presence", &self.announce_presence)
            .field("auth_tag", &self.auth_tag)
            .field("leave_on_stop", &self.leave_on_stop)
            .field("owner_pubkey", &self.owner_pubkey)
            .field("obey_owner_commands", &self.obey_owner_commands)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::BuzzConfig;

    fn read_from(variables: &[(&str, &str)]) -> Result<BuzzConfig, String> {
        let variables: HashMap<String, String> = variables
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        BuzzConfig::from_variables(|name| variables.get(name).cloned())
            .map_err(|error| error.message)
    }

    #[test]
    fn the_environment_names_the_identity_and_the_relay() {
        let config = read_from(&[
            ("NOSTR_PRIVATE_KEY", "nsec1alias"),
            ("BUZZ_RELAY_URL", "wss://relay.example"),
            ("BUZZ_AUTH_TAG", ""),
        ])
        .unwrap();
        assert_eq!(config.private_key, "nsec1alias");
        assert_eq!(config.relay_url, "wss://relay.example");
        assert_eq!(config.auth_tag, None);
        let preferred = read_from(&[
            ("BUZZ_PRIVATE_KEY", "nsec1main"),
            ("NOSTR_PRIVATE_KEY", "nsec1alias"),
            ("BUZZ_RELAY_URL", "wss://relay.example"),
            ("BUZZ_AUTH_TAG", "[\"auth\"]"),
        ])
        .unwrap();
        assert_eq!(preferred.private_key, "nsec1main");
        assert_eq!(preferred.auth_tag.as_deref(), Some("[\"auth\"]"));
    }

    #[test]
    fn no_agent_is_built_without_an_identity() {
        let no_key = read_from(&[("BUZZ_PRIVATE_KEY", ""), ("BUZZ_RELAY_URL", "wss://r")]);
        assert_eq!(
            no_key.unwrap_err(),
            "BUZZ_PRIVATE_KEY (or NOSTR_PRIVATE_KEY) is not set \u{2014} refusing to build an \
             identityless agent"
        );
        let no_relay = read_from(&[("BUZZ_PRIVATE_KEY", "nsec1main")]);
        assert_eq!(no_relay.unwrap_err(), "BUZZ_RELAY_URL is not set");
    }

    #[test]
    fn an_owner_is_read_in_lowercase_or_refused() {
        let owner = format!(" {} ", "AB".repeat(32));
        let config = BuzzConfig {
            owner_pubkey: Some(owner),
            ..BuzzConfig::new("wss://r", "k")
        };
        assert_eq!(config.owner().unwrap(), Some("ab".repeat(32)));
        for wrong in ["ab".repeat(31), "zz".repeat(32)] {
            let config = BuzzConfig {
                owner_pubkey: Some(wrong),
                ..BuzzConfig::new("wss://r", "k")
            };
            let refused = config.owner().unwrap_err().message;
            assert_eq!(
                refused,
                "owner_pubkey must be a 64-character hex Nostr pubkey"
            );
        }
    }

    #[test]
    fn no_debug_form_shows_the_key() {
        let shown = format!("{:?}", BuzzConfig::new("wss://r", "secret-key"));
        assert!(!shown.contains("secret-key"), "{shown}");
    }

    // websockets sends a relay URL's user information as Basic auth: the
    // debug form shows the URL as the source's errors write it.
    #[test]
    fn no_debug_form_shows_the_relay_url_s_credentials() {
        let config = BuzzConfig::new("wss://user:s3cret@relay.example/", "key");
        let shown = format!("{config:?}");
        assert!(
            !shown.contains("s3cret") && !shown.contains("user"),
            "{shown}"
        );
        assert!(
            shown.contains(r#"relay_url: "wss://relay.example/""#),
            "{shown}"
        );
    }
}

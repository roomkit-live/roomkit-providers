//! The agent's events, built by Block's `buzz-sdk` and signed with its key,
//! as buzzkit's native module builds them: the same builders, the same
//! checks, and the same words where one refuses.

use std::fmt::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use nostr::{Event, EventBuilder, EventId, JsonUtil as _, Keys, Kind, RelayUrl, Tag};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;

/// The kind of a NIP-98 HTTP authorization.
const KIND_HTTP_AUTH: u16 = 27235;

/// The agent's identity: its keys, which sign every event it sends.
#[derive(Clone)]
pub(crate) struct Signer {
    keys: Keys,
    /// The owner the configuration's attestation proves, checked once:
    /// buzzkit's `verified_owner_hex`.
    attested_owner: Option<String>,
}

impl std::fmt::Debug for Signer {
    /// The agent's public key, never its secret.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Signer")
            .field("public_key", &self.public_key())
            .finish_non_exhaustive()
    }
}

impl Signer {
    /// The identity of the secret key `secret`, `nsec…` or hex, whose
    /// attestation, where one is given, is checked against its public key.
    ///
    /// # Errors
    ///
    /// A secret that is no key, in buzzkit's words.
    pub(crate) fn new(secret: &str, auth_tag: Option<&str>) -> Result<Self, String> {
        let keys = Keys::parse(secret).map_err(|error| format!("invalid secret key: {error}"))?;
        let attested_owner = auth_tag.and_then(|tag| {
            match buzz_sdk::nip_oa::verify_auth_tag(tag, &keys.public_key()) {
                Ok(owner) => Some(owner.to_hex()),
                Err(error) => {
                    tracing::warn!(%error, "auth tag does not verify for this identity");
                    None
                }
            }
        });
        Ok(Self {
            keys,
            attested_owner,
        })
    }

    /// The agent's public key in hex.
    pub(crate) fn public_key(&self) -> String {
        self.keys.public_key().to_hex()
    }

    /// The owner the attestation proves, in hex; `None` where none was
    /// given or it does not verify.
    pub(crate) fn attested_owner(&self) -> Option<&str> {
        self.attested_owner.as_deref()
    }

    fn signed(&self, builder: EventBuilder) -> Result<Event, String> {
        builder
            .sign_with_keys(&self.keys)
            .map_err(|error| format!("sign: {error}"))
    }

    /// A chat message (kind 9) of `content` in the channel `channel_id`, a
    /// direct reply to `reply_to` where one is named.
    pub(crate) fn message(
        &self,
        channel_id: &str,
        content: &str,
        reply_to: Option<&str>,
    ) -> Result<Event, String> {
        let channel = channel_uuid(channel_id)?;
        let thread = reply_to
            .map(|parent| {
                // buzzkit reads the root first: the parent, for a direct reply.
                Ok::<_, String>(buzz_sdk::ThreadRef {
                    root_event_id: event_id(parent, "reply_root")?,
                    parent_event_id: event_id(parent, "reply_to")?,
                })
            })
            .transpose()?;
        let built =
            buzz_sdk::build_message(channel, content, thread.as_ref(), &[], false, &[], &[]);
        self.signed(built.map_err(|error| format!("build_message: {error}"))?)
    }

    /// A reaction (kind 7) of `emoji` to `target_event_id`.
    pub(crate) fn reaction(&self, target_event_id: &str, emoji: &str) -> Result<Event, String> {
        let target = event_id(target_event_id, "target_event_id")?;
        let built = buzz_sdk::build_reaction(target, emoji);
        self.signed(built.map_err(|error| format!("build_reaction: {error}"))?)
    }

    /// The retraction (kind 5) of the agent's reaction `reaction_event_id`.
    pub(crate) fn removed_reaction(&self, reaction_event_id: &str) -> Result<Event, String> {
        let target = event_id(reaction_event_id, "reaction_event_id")?;
        let built = buzz_sdk::build_remove_reaction(target);
        self.signed(built.map_err(|error| format!("build_remove_reaction: {error}"))?)
    }

    /// The agent's own addition to the channel `channel_id` as a bot
    /// (NIP-29, kind 9000).
    pub(crate) fn join(&self, channel_id: &str) -> Result<Event, String> {
        let channel = channel_uuid(channel_id)?;
        let role = Some(buzz_sdk::MemberRole::Bot);
        let built = buzz_sdk::build_add_member(channel, &self.public_key(), role);
        let built = built.map_err(|error| format!("build_add_member: {error}"))?;
        self.signed(built.allow_self_tagging())
    }

    /// The agent's leave of the channel `channel_id` (NIP-29, kind 9022).
    pub(crate) fn leave(&self, channel_id: &str) -> Result<Event, String> {
        let channel = channel_uuid(channel_id)?;
        let built = buzz_sdk::build_leave(channel);
        self.signed(built.map_err(|error| format!("build_leave: {error}"))?)
    }

    /// The agent's presence (kind 20001): `online` or `offline`.
    pub(crate) fn presence(&self, status: &str) -> Result<Event, String> {
        let built = buzz_sdk::build_presence_update(status);
        self.signed(built.map_err(|error| format!("build_presence: {error}"))?)
    }

    /// The NIP-42 authentication (kind 22242) answering `challenge` on the
    /// relay `relay_url`, carrying the owner's attestation `auth_tag` where
    /// one is given.
    pub(crate) fn auth(
        &self,
        challenge: &str,
        relay_url: &str,
        auth_tag: Option<&str>,
    ) -> Result<Event, String> {
        let relay =
            RelayUrl::parse(relay_url).map_err(|error| format!("invalid relay url: {error}"))?;
        let mut builder = EventBuilder::auth(challenge, relay);
        if let Some(tag) = auth_tag {
            let tag = buzz_sdk::nip_oa::parse_auth_tag(tag)
                .map_err(|error| format!("invalid auth_tag: {error}"))?;
            builder = builder.tags([tag]);
        }
        self.signed(builder)
    }

    /// The NIP-98 `Authorization` of a request `method` to `url` whose body
    /// is `body`: `Nostr ` and the event in base64, its nonce a fresh UUID
    /// and its payload the SHA-256 of the body.
    pub(crate) fn http_authorization(
        &self,
        method: &str,
        url: &str,
        body: &[u8],
    ) -> Result<String, String> {
        let nonce = Uuid::new_v4().to_string();
        let payload = hex(&Sha256::digest(body));
        let tags = [
            ["u", url],
            ["method", method],
            ["nonce", &nonce],
            ["payload", &payload],
        ];
        let tags: Result<Vec<Tag>, _> = tags.into_iter().map(Tag::parse).collect();
        let tags = tags.map_err(|error| error.to_string())?;
        let builder = EventBuilder::new(Kind::Custom(KIND_HTTP_AUTH), "").tags(tags);
        let event = builder
            .sign_with_keys(&self.keys)
            .map_err(|error| format!("NIP-98 sign: {error}"))?;
        Ok(format!("Nostr {}", STANDARD.encode(event.as_json())))
    }
}

/// `bytes` in lowercase hex.
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut hex, byte| {
        // Writing to a String cannot fail.
        let _written = write!(hex, "{byte:02x}");
        hex
    })
}

/// The channel `channel_id` names, a UUID.
fn channel_uuid(channel_id: &str) -> Result<Uuid, String> {
    Uuid::parse_str(channel_id).map_err(|error| format!("channel_id must be a UUID: {error}"))
}

/// The event `hex` names, `label` saying what it is in a refusal.
fn event_id(hex: &str, label: &str) -> Result<EventId, String> {
    EventId::from_hex(hex).map_err(|error| format!("{label} must be an event id hex: {error}"))
}

/// Whether `event`, as the relay writes it, is a Nostr event whose id is
/// the hash of its fields and whose signature its author made: buzzkit's
/// `verify_event`, `buzz-core`'s check. An event that does not read as a
/// Nostr event does not verify.
pub(crate) fn verifies(event: &serde_json::Value) -> bool {
    let Ok(event) = Event::from_json(event.to_string()) else {
        return false;
    };
    buzz_core::verify_event(&event).is_ok()
}

//! The Telegram Bot provider: Python's `TelegramBotProvider`, a room's
//! event turned into a Telegram message and sent through the Bot API
//! ([`TelegramBotApi`]), and the secret token a webhook carries checked.
//! The module `send` holds how an event is sent, `change` how a message
//! sent is edited or deleted.

mod change;
mod send;

use std::ops::Deref;
use std::sync::Arc;

use roomkit::providers::telegram::TelegramProvider;
use roomkit::{ChannelError, RoomKitError};
use roomkit_ai::ProviderError;
use roomkit_core::model::{ProviderResult, RoomEvent};
use roomkit_providers_client::delivery::TimedOutChanges;

use crate::TelegramConfig;
use crate::api::{NAME, TelegramBotApi};

/// The words a webhook check is refused in with no secret: Python's
/// `ValueError`.
const NO_SECRET: &str =
    "webhook_secret must be configured or registered for signature verification";

/// The words of Python's `hmac.compare_digest` on a text past ASCII.
const NOT_ASCII: &str = "comparing strings with non-ASCII characters is not supported";

/// Telegram's Bot provider: Python's `TelegramBotProvider`, the Bot API's
/// methods ([`TelegramBotApi`], which it derefs to) and the translation of
/// a room's event.
#[derive(Clone, Debug)]
pub struct TelegramBot {
    api: TelegramBotApi,
    /// The changes whose try timed out: Python's `_timed_out`.
    timed_out: Arc<TimedOutChanges>,
}

impl Deref for TelegramBot {
    type Target = TelegramBotApi;

    fn deref(&self) -> &TelegramBotApi {
        &self.api
    }
}

impl TelegramBot {
    /// The provider for `config`.
    ///
    /// # Errors
    ///
    /// As [`TelegramBotApi::new`].
    pub fn new(config: TelegramConfig) -> Result<Self, ProviderError> {
        TelegramBotApi::new(config).map(|api| Self {
            api,
            timed_out: Arc::default(),
        })
    }

    /// The client the provider sends with, for a replay to pace.
    #[cfg(test)]
    pub(crate) fn client_mut(&mut self) -> &mut roomkit_providers_client::Client {
        &mut self.api.client
    }

    /// Sends the requests to `address` instead: a test's fake.
    #[cfg(test)]
    pub(crate) fn point_at(&mut self, address: std::net::SocketAddr) {
        self.api.point_at(address);
    }

    /// The provider as a replay drives it: its requests go to `fake`.
    ///
    /// # Errors
    ///
    /// A `fake` that is no loopback address.
    #[cfg(feature = "replay")]
    #[doc(hidden)]
    pub fn replaying(self, fake: std::net::SocketAddr) -> Result<Self, ProviderError> {
        let timed_out = self.timed_out;
        self.api.replaying(fake).map(|api| Self { api, timed_out })
    }
}

impl TelegramProvider for TelegramBot {
    fn name(&self) -> &str {
        NAME
    }

    /// Sends `event` to the Telegram chat `to`: Python's `send(event,
    /// to)`, a composite part by part. Nothing to send, or a media Telegram
    /// cannot be sent, sends no request: its result says `empty_message` or
    /// `invalid_media`.
    async fn send(&self, event: &RoomEvent, to: &str) -> Result<ProviderResult, ChannelError> {
        Ok(self.sent(event, to).await)
    }

    /// Edits with `editMessageText` and deletes with `deleteMessage` or
    /// `deleteMessages` (RFC Appendix A.13): Python's
    /// `TelegramBotProvider.changes_by_provider_message_id`.
    fn changes_by_provider_message_id(&self) -> bool {
        true
    }

    /// Whether a webhook came from Telegram: Python's
    /// `verify_signature(payload, signature)`. `signature` is the request's
    /// `X-Telegram-Bot-Api-Secret-Token`, compared in constant time with the
    /// secret last accepted by
    /// [`set_webhook`](TelegramBotApi::set_webhook), at first the
    /// configuration's. `payload` is not read.
    ///
    /// # Errors
    ///
    /// No secret, or an empty one: Python's `ValueError`, in its words; a
    /// signature or a secret past ASCII: Python's `TypeError`, as
    /// `hmac.compare_digest` raises it.
    fn verify_signature(&self, payload: &[u8], signature: &str) -> Result<bool, ChannelError> {
        let _ = payload;
        let secret = self.current_secret().filter(|secret| !secret.is_empty());
        let Some(secret) = secret else {
            return Err(ChannelError::from(RoomKitError::Value(
                NO_SECRET.to_owned(),
            )));
        };
        if !signature.is_ascii() || !secret.is_ascii() {
            return Err(ChannelError::from(RoomKitError::Type(NOT_ASCII.to_owned())));
        }
        Ok(constant_time_eq(signature.as_bytes(), secret.as_bytes()))
    }
}

/// Whether `a` and `b` are the same bytes, in a time that depends on their
/// lengths alone.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let differs = a
        .iter()
        .zip(b)
        .fold(u8::from(a.len() != b.len()), |acc, (x, y)| acc | (x ^ y));
    differs == 0
}

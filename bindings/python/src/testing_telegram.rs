//! A scripted Telegram provider, for the tests of the Telegram crossing:
//! it speaks no wire and belongs to no vendor.
//!
//! It is a Telegram vendor of no vendor ([`TELEGRAM_VENDOR`]), so that
//! what every Telegram vendor's entries do is tested with none: a script
//! is its configuration. A send writes the measure the script gives, then
//! fails or answers as the script asks, its answer repeating what it was
//! handed and the secrets it was built with. Its signature check and its
//! webhook reader answer from what they are given.

use std::net::SocketAddr;

use roomkit::providers::telegram::TelegramProvider;
use roomkit::telemetry::{RecordMetricOptions, current_telemetry};
use roomkit::{ChannelError, RoomKitError};
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_core::model::{
    ChannelId, EventContent, InboundMessage, Metadata, ProviderResult, RoomEvent, TextContent,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::sms_vendor::Keys;
use super::telegram_vendor::{Answering, Downloading, TelegramEntries, TelegramVendor};

/// What a scripted Telegram provider does, as its test writes it.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct TelegramScript {
    /// The name it gives itself: the one its vendor states unless given.
    name: Option<String>,
    /// Its token, which crosses apart: the JSON form holds it masked.
    bot_token: Option<String>,
    /// A second secret, which crosses apart too.
    webhook_secret: Option<String>,
    /// How long its request took, in milliseconds, written as the send's
    /// measure before anything else.
    send_ms: Option<f64>,
    /// A provider's failure the send ends with, in these words.
    fails: Option<String>,
    /// The error of a refusal the send answers with.
    refuses: Option<String>,
    /// Whether it says it changes a message by the platform's ids.
    changes_by_provider_message_id: bool,
}

/// The scripted Telegram provider.
#[derive(Debug)]
pub(crate) struct ScriptedTelegram {
    script: TelegramScript,
}

/// The name a scripted Telegram provider is recorded as, and its label.
const RECORDED_AS: &str = "ScriptedTelegramProvider";
const LABEL: &str = "scripted";

impl ScriptedTelegram {
    /// Writes the script's measure on the telemetry of the call, if any.
    fn measured(&self) {
        let (Some(milliseconds), Some(telemetry)) = (self.script.send_ms, current_telemetry())
        else {
            return;
        };
        let options = RecordMetricOptions {
            unit: "ms".to_owned(),
            attributes: Metadata::from_iter([("provider".to_owned(), Value::from(self.name()))]),
        };
        telemetry.record_metric("roomkit.delivery.send_ms", milliseconds, options);
    }
}

impl TelegramProvider for ScriptedTelegram {
    fn name(&self) -> &str {
        self.script.name.as_deref().unwrap_or(RECORDED_AS)
    }

    fn changes_by_provider_message_id(&self) -> bool {
        self.script.changes_by_provider_message_id
    }

    // Lazy: the measure is written under the telemetry the send runs in,
    // which wraps the future, not the call that makes it.
    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the answer is made as the send is polled, under its telemetry"
    )]
    async fn send(&self, event: &RoomEvent, to: &str) -> Result<ProviderResult, ChannelError> {
        self.answered(event, to)
    }

    /// `true` when `signature` is the webhook secret, a `|` and the payload as
    /// text; a `ValueError` with no webhook secret, as Python's.
    fn verify_signature(&self, payload: &[u8], signature: &str) -> Result<bool, ChannelError> {
        self.verified(payload, signature)
    }
}

impl ScriptedTelegram {
    /// What a send handed `event` and `to` gives, as the script writes it.
    fn answered(&self, event: &RoomEvent, to: &str) -> Result<ProviderResult, ChannelError> {
        self.measured();
        if let Some(said) = &self.script.fails {
            let options = ProviderErrorOptions {
                provider: LABEL.to_owned(),
                ..ProviderErrorOptions::default()
            };
            return Err(ChannelError::from(ProviderError::new(
                said.clone(),
                options,
            )));
        }
        let handed = Metadata::from_iter([
            ("event".to_owned(), Value::from(event.id.as_str())),
            ("to".to_owned(), Value::from(to)),
            (
                "bot_token".to_owned(),
                Value::from(self.script.bot_token.clone()),
            ),
            (
                "webhook_secret".to_owned(),
                Value::from(self.script.webhook_secret.clone()),
            ),
        ]);
        Ok(ProviderResult {
            provider_message_id: self
                .script
                .refuses
                .is_none()
                .then(|| "scripted-1".to_owned()),
            error: self.script.refuses.clone(),
            metadata: handed,
            ..ProviderResult::new(self.script.refuses.is_none())
        })
    }

    /// Whether `signature` is the webhook secret, a `|` and the payload.
    fn verified(&self, payload: &[u8], signature: &str) -> Result<bool, ChannelError> {
        let Some(secret) = self.script.webhook_secret.as_deref() else {
            return Err(ChannelError::from(RoomKitError::Value(
                "the script has no webhook secret".to_owned(),
            )));
        };
        let expected = format!("{secret}|{}", String::from_utf8_lossy(payload));
        Ok(signature == expected)
    }
}

/// The scripted Telegram provider as a vendor: its script is its
/// configuration.
#[derive(Debug)]
pub(crate) struct ScriptedTelegramVendor;

impl TelegramVendor for ScriptedTelegramVendor {
    type Config = TelegramScript;
    type Provider = ScriptedTelegram;

    const NAME: &'static str = "scripted";
    const RECORDED_AS: &'static str = RECORDED_AS;
    const LABEL: &'static str = LABEL;

    fn keyed(mut config: TelegramScript, keys: &Keys) -> TelegramScript {
        config.bot_token = keys.get("bot_token").cloned().flatten();
        config.webhook_secret = keys.get("webhook_secret").cloned().flatten();
        config
    }

    fn built(config: TelegramScript) -> Result<ScriptedTelegram, ProviderError> {
        Ok(ScriptedTelegram { script: config })
    }

    fn replaying(
        _provider: ScriptedTelegram,
        _fake: SocketAddr,
    ) -> Result<ScriptedTelegram, ProviderError> {
        Err(ProviderError::from(
            "a scripted provider has no wire to replay".to_owned(),
        ))
    }

    /// One message of each item of the payload's `messages`, its `from` and
    /// `text`; refused where the payload's `raises` is `value`.
    fn webhook(
        payload: &Metadata,
        channel_id: &ChannelId,
    ) -> Result<Vec<InboundMessage>, ChannelError> {
        if payload.get("raises").and_then(Value::as_str) == Some("value") {
            return Err(ChannelError::from(RoomKitError::Value(
                "the payload is refused".to_owned(),
            )));
        }
        let items = payload.get("messages").and_then(Value::as_array);
        let text = |item: &Value, field: &str| {
            item.get(field)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        Ok(items
            .into_iter()
            .flatten()
            .map(|item| {
                let content = EventContent::Text(TextContent::new(text(item, "text")));
                InboundMessage::new(channel_id.clone(), text(item, "from"), content)
            })
            .collect())
    }

    /// The method and its keywords, given back; a `ValueError` for the
    /// method `raises`.
    fn api_call<'a>(
        _provider: &'a ScriptedTelegram,
        method: &'a str,
        arguments: &'a Metadata,
    ) -> Answering<'a> {
        Box::pin(async move {
            if method == "raises" {
                return Err(ChannelError::from(RoomKitError::Value(
                    "the method is refused".to_owned(),
                )));
            }
            Ok(serde_json::json!({"method": method, "arguments": arguments}))
        })
    }

    /// The path's bytes, or `None` for the path `missing`.
    fn download<'a>(_provider: &'a ScriptedTelegram, file_path: &'a str) -> Downloading<'a> {
        Box::pin(async move { (file_path != "missing").then(|| file_path.as_bytes().to_vec()) })
    }

    /// The reader and its keywords, given back; a `TypeError` for the
    /// reader `raises`.
    fn read(function: &str, arguments: &Metadata) -> Result<Value, ChannelError> {
        if function == "raises" {
            return Err(ChannelError::from(RoomKitError::Type(
                "the reader is refused".to_owned(),
            )));
        }
        Ok(serde_json::json!({"function": function, "arguments": arguments}))
    }
}

/// The entries of the scripted Telegram provider, beside the vendors'.
pub(crate) static TELEGRAM_VENDOR: TelegramEntries =
    TelegramEntries::of::<ScriptedTelegramVendor>();

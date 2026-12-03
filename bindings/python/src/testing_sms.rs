//! A scripted SMS provider, for the tests of the SMS crossing: it speaks
//! no wire and belongs to no vendor.
//!
//! It is an SMS vendor of no vendor ([`SMS_VENDOR`]), so that what every SMS
//! vendor's entries do is tested with none: a script is its configuration.
//! A send waits for good, or writes the measure the script gives, then
//! fails, panics or answers as the script asks, its answer repeating what
//! it was handed and the secrets and options it was built with. Its
//! signature check, its webhook readers and its split MMS answer from what
//! they are given, so that a test reads what crossed.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Mutex, PoisonError};

use roomkit::providers::sms::{SendOptions, SmsProvider, WebhookMeta};
use roomkit::telemetry::{RecordMetricOptions, current_telemetry};
use roomkit::{ChannelError, ClassedError, RoomKitError};
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_core::model::{
    ChannelId, EventContent, InboundMessage, Metadata, ProviderResult, RoomEvent, TextContent,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::sms_vendor::{Keys, Options, Parsed, SmsEntries, SmsVendor, TimedOut};

/// What a scripted SMS provider does, as its test writes it.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct SmsScript {
    /// The name it gives itself: the one its vendor states unless given.
    name: Option<String>,
    /// The number it sends from.
    from_number: String,
    /// Its key, which crosses apart: the JSON form holds it masked.
    api_key: Option<String>,
    /// A second secret, which crosses apart too.
    webhook_secret: Option<String>,
    /// How long its request took, in milliseconds, written as the send's
    /// measure before anything else.
    send_ms: Option<f64>,
    /// A provider's failure the send ends with, in these words.
    fails: Option<String>,
    /// A failure of no provider the send ends with, in these words.
    fails_otherwise: Option<String>,
    /// The error of a refusal the send answers with.
    refuses: Option<String>,
    /// Whether the send panics.
    panics: bool,
    /// Whether the send waits for good, as a request no answer comes to.
    hangs: bool,
    /// The Python class the signature check raises, in these words: `value`,
    /// `type` or `not_implemented`.
    verify_raises: Option<String>,
}

/// The scripted SMS provider.
#[derive(Debug)]
pub(crate) struct ScriptedSms {
    script: SmsScript,
    /// What its class was handed beside the configuration.
    options: Options,
    /// The first parts kept, by their key.
    kept: Mutex<HashMap<String, (Metadata, ChannelId)>>,
}

impl ScriptedSms {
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

    /// What a send handed `event`, `to` and `options` gives, as the script
    /// writes it.
    fn answered(
        &self,
        event: &RoomEvent,
        to: &str,
        options: SendOptions,
    ) -> Result<ProviderResult, ChannelError> {
        self.measured();
        assert!(!self.script.panics, "the script asks a panic");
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
        if let Some(said) = &self.script.fails_otherwise {
            return Err(ChannelError::from(said.clone()));
        }
        let handed = Metadata::from_iter([
            ("event".to_owned(), Value::from(event.id.as_str())),
            ("to".to_owned(), Value::from(to)),
            ("from_".to_owned(), Value::from(options.from_)),
            (
                "api_key".to_owned(),
                Value::from(self.script.api_key.clone()),
            ),
            (
                "webhook_secret".to_owned(),
                Value::from(self.script.webhook_secret.clone()),
            ),
            ("options".to_owned(), Value::Object(self.options.clone())),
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
}

impl SmsProvider for ScriptedSms {
    fn name(&self) -> &str {
        self.script.name.as_deref().unwrap_or(RECORDED_AS)
    }

    fn from_number(&self) -> &str {
        &self.script.from_number
    }

    async fn send(
        &self,
        event: &RoomEvent,
        to: &str,
        options: SendOptions,
    ) -> Result<ProviderResult, ChannelError> {
        if self.script.hangs {
            std::future::pending::<()>().await;
        }
        self.answered(event, to, options)
    }
}

/// The name a scripted SMS provider is recorded as, and its label.
const RECORDED_AS: &str = "ScriptedSMSProvider";
const LABEL: &str = "scripted";

/// The text `field` of `payload`, an empty one where it has none.
fn text(payload: &Metadata, field: &str) -> String {
    let value = payload.get(field).and_then(Value::as_str);
    value.unwrap_or_default().to_owned()
}

/// The message of `payload`'s `from` and `text` on `channel_id`, its
/// metadata `extra`; refused where the payload's `raises` says: `value` or
/// `type`.
fn message_of(
    payload: &Metadata,
    channel_id: &ChannelId,
    extra: Metadata,
) -> Result<InboundMessage, RoomKitError> {
    match payload.get("raises").and_then(Value::as_str) {
        Some("value") => return Err(RoomKitError::Value("the payload is refused".to_owned())),
        Some("type") => return Err(RoomKitError::Type("the payload is no dict".to_owned())),
        _ => {}
    }
    let content = EventContent::Text(TextContent::new(text(payload, "text")));
    let mut message = InboundMessage::new(channel_id.clone(), text(payload, "from"), content);
    message.metadata = extra;
    Ok(message)
}

/// The scripted SMS provider as a vendor: its script is its configuration.
#[derive(Debug)]
pub(crate) struct ScriptedSmsVendor;

impl SmsVendor for ScriptedSmsVendor {
    type Config = SmsScript;
    type Provider = ScriptedSms;

    const NAME: &'static str = "scripted";
    const RECORDED_AS: &'static str = RECORDED_AS;
    const LABEL: &'static str = LABEL;

    fn keyed(mut config: SmsScript, keys: &Keys) -> SmsScript {
        config.api_key = keys.get("api_key").cloned().flatten();
        config.webhook_secret = keys.get("webhook_secret").cloned().flatten();
        config
    }

    fn built(config: SmsScript, options: &Options) -> Result<ScriptedSms, ProviderError> {
        Ok(ScriptedSms {
            script: config,
            options: options.clone(),
            kept: Mutex::default(),
        })
    }

    fn replaying(_provider: ScriptedSms, _fake: SocketAddr) -> Result<ScriptedSms, ProviderError> {
        Err(ProviderError::from(
            "a scripted provider has no wire to replay".to_owned(),
        ))
    }

    /// `true` when `signature` is the webhook secret, a `|`, the payload as
    /// text, a `|` and the options' JSON form, its members sorted: what
    /// crossed, all of it.
    fn verified(
        provider: &ScriptedSms,
        payload: &[u8],
        signature: &str,
        options: &Options,
        now: Option<f64>,
    ) -> Result<bool, ChannelError> {
        let said = "the script refuses the signature".to_owned();
        match provider.script.verify_raises.as_deref() {
            Some("value") => return Err(ChannelError::from(RoomKitError::Value(said))),
            Some("type") => return Err(ChannelError::from(RoomKitError::Type(said))),
            Some("not_implemented") => {
                let unsupported = std::io::Error::other(said);
                return Err(ChannelError::from(ClassedError::new(
                    "NotImplementedError",
                    unsupported,
                )));
            }
            _ => {}
        }
        let mut options = options.clone();
        if let Some(now) = now {
            options.insert("now".to_owned(), Value::from(now));
        }
        let secret = provider
            .script
            .webhook_secret
            .as_deref()
            .unwrap_or_default();
        let sorted: std::collections::BTreeMap<&String, &Value> = options.iter().collect();
        let options = serde_json::to_string(&sorted).unwrap_or_default();
        let expected = format!("{secret}|{}|{options}", String::from_utf8_lossy(payload));
        Ok(signature == expected)
    }

    fn webhook(
        payload: &Metadata,
        channel_id: &ChannelId,
        options: &Options,
    ) -> Option<Result<InboundMessage, ChannelError>> {
        let extra = Metadata::from_iter([("options".to_owned(), Value::Object(options.clone()))]);
        Some(message_of(payload, channel_id, extra).map_err(ChannelError::from))
    }

    fn webhook_meta(payload: &Metadata) -> Result<WebhookMeta, RoomKitError> {
        let external_id = payload.get("id").and_then(Value::as_str).map(str::to_owned);
        let timestamp = payload.get("at").and_then(Value::as_str);
        let timestamp = timestamp.and_then(|written| written.parse().ok());
        Ok(WebhookMeta::new(
            LABEL,
            text(payload, "from"),
            text(payload, "to"),
            text(payload, "text"),
            external_id,
            timestamp,
            payload.clone(),
        ))
    }

    /// A payload whose `part` is `first` is kept under its `key`; any other
    /// is a message.
    fn untimed(
        provider: &ScriptedSms,
        payload: &Metadata,
        channel_id: &ChannelId,
    ) -> Option<Result<Parsed, RoomKitError>> {
        if payload.get("part").and_then(Value::as_str) == Some("first") {
            let key = text(payload, "key");
            let mut kept = provider.kept.lock().unwrap_or_else(PoisonError::into_inner);
            kept.insert(key.clone(), (payload.clone(), channel_id.clone()));
            return Some(Ok(Parsed::Kept(key)));
        }
        let message = message_of(payload, channel_id, Metadata::new());
        Some(message.map(|message| Parsed::Message(Box::new(message))))
    }

    fn timed_out(provider: &ScriptedSms, key: &str) -> Option<TimedOut> {
        let mut kept = provider.kept.lock().unwrap_or_else(PoisonError::into_inner);
        let (payload, channel_id) = kept.remove(key)?;
        let sender = payload.get("from").and_then(Value::as_str);
        Some(TimedOut {
            message: message_of(&payload, &channel_id, Metadata::new()),
            sender: sender.map(str::to_owned),
        })
    }
}

/// The entries of the scripted SMS provider, beside the vendors'.
pub(crate) static SMS_VENDOR: SmsEntries = SmsEntries::of::<ScriptedSmsVendor>();

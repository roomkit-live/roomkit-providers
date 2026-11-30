//! A scripted RCS provider, for the tests of the RCS crossing: it speaks
//! no wire and belongs to no vendor.
//!
//! It is an RCS vendor of no vendor ([`RCS_VENDOR`]), so that what every RCS
//! vendor's entries do is tested with none: a script is its configuration.
//! A send waits for good, or writes the measure the script gives, then
//! fails, panics or answers as the script asks, its answer repeating what
//! it was handed and the secrets and options it was built with. Its check
//! of a number answers or refuses as the script says, and its signature
//! check and its webhook reader answer from what they are given, so that a
//! test reads what crossed.

use std::future::{Future, ready};
use std::net::SocketAddr;

use roomkit::providers::rcs::{RcsDeliveryResult, RcsProvider, SendOptions};
use roomkit::telemetry::{RecordMetricOptions, current_telemetry};
use roomkit::{ChannelError, ClassedError, RoomKitError};
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_core::model::{
    ChannelId, EventContent, InboundMessage, Metadata, RoomEvent, TextContent,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::rcs_vendor::{RcsEntries, RcsVendor};
use super::sms_vendor::{Keys, Options};

/// What a scripted RCS provider does, as its test writes it.
#[derive(Debug, Deserialize, Serialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "a test's script: each flag is one behaviour it asks"
)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct RcsScript {
    /// The name it gives itself: the one its vendor states unless given.
    name: Option<String>,
    /// The agent it sends as.
    sender_id: String,
    /// Whether it can fall back to SMS.
    supports_fallback: bool,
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
    /// Whether a send that allows the fallback is carried over SMS.
    falls_back: bool,
    /// Whether the send panics.
    panics: bool,
    /// Whether the send waits for good, as a request no answer comes to.
    hangs: bool,
    /// What a check of a number answers: the number is `capable` unless
    /// `capability_raises` names the class it raises: `not_implemented`,
    /// `value` or `provider`.
    capable: bool,
    capability_raises: Option<String>,
    /// The Python class the signature check raises, in these words: `value`,
    /// `type` or `not_implemented`.
    verify_raises: Option<String>,
}

impl Default for RcsScript {
    fn default() -> Self {
        Self {
            name: None,
            sender_id: String::new(),
            supports_fallback: true,
            api_key: None,
            webhook_secret: None,
            send_ms: None,
            fails: None,
            fails_otherwise: None,
            refuses: None,
            falls_back: false,
            panics: false,
            hangs: false,
            capable: false,
            capability_raises: None,
            verify_raises: None,
        }
    }
}

/// The scripted RCS provider.
#[derive(Debug)]
pub(crate) struct ScriptedRcs {
    script: RcsScript,
    /// What its class was handed beside the configuration.
    options: Options,
}

/// The name a scripted RCS provider is recorded as, and its label.
const RECORDED_AS: &str = "ScriptedRCSProvider";
const LABEL: &str = "scripted";

/// A provider's failure in `said`, of the scripted provider.
fn failed(said: &str) -> ChannelError {
    let options = ProviderErrorOptions {
        provider: LABEL.to_owned(),
        ..ProviderErrorOptions::default()
    };
    ChannelError::from(ProviderError::new(said.to_owned(), options))
}

/// Python's error of the class `class` names, in `said`.
fn classed(class: &str, said: &str) -> Option<ChannelError> {
    match class {
        "value" => Some(ChannelError::from(RoomKitError::Value(said.to_owned()))),
        "type" => Some(ChannelError::from(RoomKitError::Type(said.to_owned()))),
        "not_implemented" => Some(ChannelError::from(ClassedError::new(
            "NotImplementedError",
            std::io::Error::other(said.to_owned()),
        ))),
        "provider" => Some(failed(said)),
        _ => None,
    }
}

impl ScriptedRcs {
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
    ) -> Result<RcsDeliveryResult, ChannelError> {
        self.measured();
        assert!(!self.script.panics, "the script asks a panic");
        if let Some(said) = &self.script.fails {
            return Err(failed(said));
        }
        if let Some(said) = &self.script.fails_otherwise {
            return Err(ChannelError::from(said.clone()));
        }
        let handed = Metadata::from_iter([
            ("event".to_owned(), Value::from(event.id.as_str())),
            ("to".to_owned(), Value::from(to)),
            ("fallback".to_owned(), Value::from(options.fallback)),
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
        let over_sms = self.script.falls_back && options.fallback;
        Ok(RcsDeliveryResult {
            provider_message_id: self
                .script
                .refuses
                .is_none()
                .then(|| "scripted-1".to_owned()),
            error: self.script.refuses.clone(),
            metadata: handed,
            channel_used: if over_sms { "sms" } else { "rcs" }.to_owned(),
            fallback: over_sms,
            ..RcsDeliveryResult::new(self.script.refuses.is_none())
        })
    }
}

impl RcsProvider for ScriptedRcs {
    fn name(&self) -> &str {
        self.script.name.as_deref().unwrap_or(RECORDED_AS)
    }

    fn sender_id(&self) -> &str {
        &self.script.sender_id
    }

    fn supports_fallback(&self) -> bool {
        self.script.supports_fallback
    }

    async fn send(
        &self,
        event: &RoomEvent,
        to: &str,
        options: SendOptions,
    ) -> Result<RcsDeliveryResult, ChannelError> {
        if self.script.hangs {
            std::future::pending::<()>().await;
        }
        self.answered(event, to, options)
    }

    /// The script's answer, or the error of the class it names, which says
    /// the number asked about.
    fn check_capability(
        &self,
        phone_number: &str,
    ) -> impl Future<Output = Result<bool, ChannelError>> + Send {
        let said = format!("the script refuses {phone_number}");
        let class = self.script.capability_raises.as_deref().unwrap_or_default();
        ready(match classed(class, &said) {
            Some(error) => Err(error),
            None => Ok(self.script.capable),
        })
    }
}

/// The text `field` of `payload`, an empty one where it has none.
fn text(payload: &Metadata, field: &str) -> String {
    let value = payload.get(field).and_then(Value::as_str);
    value.unwrap_or_default().to_owned()
}

/// The scripted RCS provider as a vendor: its script is its configuration.
#[derive(Debug)]
pub(crate) struct ScriptedRcsVendor;

impl RcsVendor for ScriptedRcsVendor {
    type Config = RcsScript;
    type Provider = ScriptedRcs;

    const NAME: &'static str = "scripted";
    const RECORDED_AS: &'static str = RECORDED_AS;
    const LABEL: &'static str = LABEL;

    fn keyed(mut config: RcsScript, keys: &Keys) -> RcsScript {
        config.api_key = keys.get("api_key").cloned().flatten();
        config.webhook_secret = keys.get("webhook_secret").cloned().flatten();
        config
    }

    fn built(config: RcsScript, options: &Options) -> Result<ScriptedRcs, ProviderError> {
        Ok(ScriptedRcs {
            script: config,
            options: options.clone(),
        })
    }

    fn replaying(_provider: ScriptedRcs, _fake: SocketAddr) -> Result<ScriptedRcs, ProviderError> {
        Err(ProviderError::from(
            "a scripted provider has no wire to replay".to_owned(),
        ))
    }

    /// `true` when `signature` is the webhook secret, a `|`, the payload as
    /// text, a `|` and the options' JSON form, its members sorted: what
    /// crossed, all of it.
    fn verified(
        provider: &ScriptedRcs,
        payload: &[u8],
        signature: &str,
        options: &Options,
        now: Option<f64>,
    ) -> Result<bool, ChannelError> {
        let class = provider.script.verify_raises.as_deref().unwrap_or_default();
        if let Some(error) = classed(class, "the script refuses the signature") {
            return Err(error);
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

    /// The message of the payload's `from` and `text`, its metadata the
    /// reader's keywords; refused where the payload's `raises` says: `value`
    /// or `type`.
    fn webhook(
        payload: &Metadata,
        channel_id: &ChannelId,
        options: &Options,
    ) -> Result<InboundMessage, ChannelError> {
        let class = payload.get("raises").and_then(Value::as_str);
        if let Some(error) = class.and_then(|class| classed(class, "the payload is refused")) {
            return Err(error);
        }
        let content = EventContent::Text(TextContent::new(text(payload, "text")));
        let mut message = InboundMessage::new(channel_id.clone(), text(payload, "from"), content);
        message.metadata =
            Metadata::from_iter([("options".to_owned(), Value::Object(options.clone()))]);
        Ok(message)
    }
}

/// The entries of the scripted RCS provider, beside the vendors'.
pub(crate) static RCS_VENDOR: RcsEntries = RcsEntries::of::<ScriptedRcsVendor>();

//! A scripted email provider, for the tests of the email crossing: it
//! speaks no wire and belongs to no vendor.
//!
//! It is an email vendor of no vendor ([`EMAIL_VENDOR`]), so that what every
//! email vendor's entries do is tested with none: a script is its
//! configuration. It waits for good, or writes the measure the script gives,
//! then fails, panics or answers as the script asks; an answer repeats in
//! its metadata what the send was handed.

use std::net::SocketAddr;

use roomkit::ChannelError;
use roomkit::providers::email::{EmailProvider, SendOptions};
use roomkit::telemetry::{RecordMetricOptions, current_telemetry};
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_core::model::{Metadata, ProviderResult, RoomEvent};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::email_vendor::{EmailEntries, EmailVendor};

/// What a scripted email provider does, as its test writes it.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct EmailScript {
    /// The name it gives itself: the one its vendor states unless given.
    name: Option<String>,
    /// The key it was built with, which crosses apart.
    #[serde(skip_serializing)]
    api_key: Option<String>,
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
}

/// The scripted email provider.
#[derive(Debug)]
pub(crate) struct ScriptedEmails {
    script: EmailScript,
}

impl ScriptedEmails {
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

impl ScriptedEmails {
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
            let failure = ProviderError::new(said.clone(), options);
            return Err(ChannelError::from(failure));
        }
        if let Some(said) = &self.script.fails_otherwise {
            return Err(ChannelError::from(said.clone()));
        }
        let handed = Metadata::from_iter([
            ("event".to_owned(), Value::from(event.id.as_str())),
            ("to".to_owned(), Value::from(to)),
            ("from_".to_owned(), Value::from(options.from_)),
            ("subject".to_owned(), Value::from(options.subject)),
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

impl EmailProvider for ScriptedEmails {
    fn name(&self) -> &str {
        self.script.name.as_deref().unwrap_or(RECORDED_AS)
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

/// The name a scripted email provider is recorded as, and its label.
const RECORDED_AS: &str = "ScriptedEmailProvider";
const LABEL: &str = "scripted";

/// The scripted email provider as a vendor: its script is its
/// configuration.
#[derive(Debug)]
pub(crate) struct ScriptedEmailVendor;

impl EmailVendor for ScriptedEmailVendor {
    type Config = EmailScript;
    type Provider = ScriptedEmails;

    const NAME: &'static str = "scripted";
    const RECORDED_AS: &'static str = RECORDED_AS;
    const LABEL: &'static str = LABEL;

    fn keyed(mut config: EmailScript, key: Option<String>) -> EmailScript {
        config.api_key = key;
        config
    }

    fn built(config: EmailScript) -> Result<ScriptedEmails, ProviderError> {
        Ok(ScriptedEmails { script: config })
    }

    fn replaying(
        _provider: ScriptedEmails,
        _fake: SocketAddr,
    ) -> Result<ScriptedEmails, ProviderError> {
        Err(ProviderError::from(
            "a scripted provider has no wire to replay".to_owned(),
        ))
    }
}

/// The entries of the scripted email provider, beside the vendors'.
pub(crate) static EMAIL_VENDOR: EmailEntries = EmailEntries::of::<ScriptedEmailVendor>();

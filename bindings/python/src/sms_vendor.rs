//! What an SMS vendor gives the native module, and the entries every SMS
//! vendor gets for it: as `email_vendor` does for the email ones.
//!
//! An SMS vendor's module of `vendors` states its configuration, how its
//! provider is built from it and from what its Python class takes beside
//! it, how its signature check reads the arguments of Python's, its webhook
//! readers, and the names `RoomKit` knows it by ([`SmsVendor`]). Every entry
//! Python calls is written here once: the provider built from the JSON form
//! of its configuration, its secrets crossing apart and opened here, the
//! provider a replay drives, and the readers of a webhook by the vendor's
//! name.

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};

use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyDict;
use roomkit::providers::sms::{SmsProvider, VerifySignatureOptions, WebhookMeta};
use roomkit::{ChannelError, RoomKitError};
use roomkit_ai::ProviderError;
use roomkit_core::model::{ChannelId, InboundMessage, Metadata};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use super::errors::{Failure, guarded};
use super::provider::written;
use super::sms::{PythonSmsProvider, raised};
use super::vendor::key_of;
use super::vendors;

/// What a Python call takes beside its first arguments, by name, as the
/// package's class hands it on: its keywords, `null` where left out.
pub(crate) type Options = Map<String, Value>;

/// The secrets of a configuration, by the name of the member each is: they
/// cross apart from the JSON form, which writes them masked.
pub(crate) type Keys = BTreeMap<String, Option<String>>;

/// What a webhook gives a provider that times the first part of a split
/// MMS itself: the message, with the key of the first part it joined, or
/// the key the first part is kept under.
#[derive(Debug)]
pub(crate) enum Parsed {
    /// The webhook's message.
    Message(Box<InboundMessage>),
    /// The message of a split MMS's second part, joined with its first,
    /// and the key the first was kept under.
    Joined(Box<InboundMessage>, String),
    /// The key a first part is kept under, which the host times.
    Kept(String),
}

/// A first part of a split MMS, taken out once its rest did not come in
/// its time.
#[derive(Debug)]
pub(crate) struct TimedOut {
    /// The message of its text alone.
    pub(crate) message: Result<InboundMessage, RoomKitError>,
    /// Its sender as the webhook has it, written as Python's `str()` writes
    /// it; `None` where the webhook has none: what the warning of a text
    /// dropped names.
    pub(crate) sender: Option<String>,
}

/// An SMS vendor's own part: what its module of `vendors` writes.
pub(crate) trait SmsVendor: 'static {
    /// The provider's configuration, read and written in the JSON form of
    /// its Python model.
    type Config: DeserializeOwned + Serialize;

    /// The provider.
    type Provider: SmsProvider;

    /// The name the package asks for the vendor by, among SMS vendors.
    const NAME: &'static str;

    /// The name `RoomKit` records the provider under, which its
    /// [`name`](SmsProvider::name) must answer.
    const RECORDED_AS: &'static str;

    /// What the provider's failures carry as their provider.
    const LABEL: &'static str;

    /// `config` with its secrets, `keys`.
    fn keyed(config: Self::Config, keys: &Keys) -> Self::Config;

    /// The provider `config` configures; `options` holds what its Python
    /// class takes beside the configuration.
    fn built(config: Self::Config, options: &Options) -> Result<Self::Provider, ProviderError>;

    /// `provider` as a replay of recorded cases drives it: sending to
    /// `fake`, a loopback address.
    fn replaying(
        provider: Self::Provider,
        fake: SocketAddr,
    ) -> Result<Self::Provider, ProviderError>;

    /// Whether `signature` signs `payload`, as Python's
    /// `verify_signature(payload, signature, timestamp=None, ...)` decides:
    /// `options` holds its other arguments by name, `now` the clock a
    /// replay stops (seconds since 1970) for a check that reads one. The
    /// interface's check by default.
    ///
    /// # Errors
    ///
    /// What Python's raises.
    fn verified(
        provider: &Self::Provider,
        payload: &[u8],
        signature: &str,
        options: &Options,
        now: Option<f64>,
    ) -> Result<bool, ChannelError> {
        let _ = now;
        let timestamp = text_option(options, "timestamp")?;
        provider.verify_signature(payload, signature, VerifySignatureOptions { timestamp })
    }

    /// Python's `parse_<vendor>_webhook(payload, channel_id, ...)`, `options`
    /// holding its keywords; `None` for a vendor that has none.
    fn webhook(
        payload: &Metadata,
        channel_id: &ChannelId,
        options: &Options,
    ) -> Option<Result<InboundMessage, ChannelError>> {
        let _ = (payload, channel_id, options);
        None
    }

    /// The vendor's reader of a webhook's `WebhookMeta`: what it says,
    /// normalized.
    ///
    /// # Errors
    ///
    /// What the vendor's reader refuses.
    fn webhook_meta(payload: &Metadata) -> Result<WebhookMeta, RoomKitError>;

    /// The provider's `parse_inbound(payload, channel_id)` with no timer,
    /// for a vendor that joins the two webhooks of a split MMS; `None` for
    /// any other.
    fn untimed(
        provider: &Self::Provider,
        payload: &Metadata,
        channel_id: &ChannelId,
    ) -> Option<Result<Parsed, RoomKitError>> {
        let _ = (provider, payload, channel_id);
        None
    }

    /// The first part kept under `key`, taken out once its time passed;
    /// `None` once it is no longer kept, and for a vendor that keeps none.
    fn timed_out(provider: &Self::Provider, key: &str) -> Option<TimedOut> {
        let _ = (provider, key);
        None
    }
}

/// The text option `name` of `options`: `None` where left out or `None`.
///
/// # Errors
///
/// A `TypeError` for any other value than a text.
pub(crate) fn text_option(options: &Options, name: &str) -> Result<Option<String>, ChannelError> {
    match options.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(ChannelError::from(RoomKitError::Type(format!(
            "{name} must be a str or None"
        )))),
    }
}

/// The entries of one SMS vendor, as the module looks them up by name.
#[derive(Debug)]
pub(crate) struct SmsEntries {
    name: &'static str,
    label: &'static str,
    provider:
        fn(Python<'_>, &str, &Keys, &Options, Option<SocketAddr>) -> PyResult<PythonSmsProvider>,
    form: fn(Python<'_>, &str) -> PyResult<String>,
    webhook: fn(&Metadata, &ChannelId, &Options) -> Option<Result<InboundMessage, ChannelError>>,
    webhook_meta: fn(&Metadata) -> Result<WebhookMeta, RoomKitError>,
}

impl SmsEntries {
    /// The entries of the SMS vendor `V`.
    pub(crate) const fn of<V: SmsVendor>() -> Self {
        Self {
            name: V::NAME,
            label: V::LABEL,
            provider: provider_of::<V>,
            form: form_of::<V>,
            webhook: V::webhook,
            webhook_meta: V::webhook_meta,
        }
    }
}

/// The provider `config_json` configures, with the secrets `keys` and what
/// the class takes beside, `options`, sending to `fake` instead where it
/// names one: for a replay.
fn provider_of<V: SmsVendor>(
    py: Python<'_>,
    config_json: &str,
    keys: &Keys,
    options: &Options,
    fake: Option<SocketAddr>,
) -> PyResult<PythonSmsProvider> {
    let config: V::Config = read(config_json)?;
    let config = V::keyed(config, keys);
    let built = V::built(config, options);
    let built = match fake {
        Some(fake) => built.and_then(|provider| V::replaying(provider, fake)),
        None => built,
    };
    let provider = built.map_err(|error| Failure::from(error).raised(py))?;
    let held = PythonSmsProvider::holding::<V>(provider);
    if held.name() == V::RECORDED_AS {
        Ok(held)
    } else {
        Err(Failure::misnamed(V::LABEL).raised(py))
    }
}

/// The configuration `config_json` writes, read and written back: what
/// the reader refuses is a `ValueError`, a member left out takes its
/// default, a base URL is checked and written as Python's validator writes
/// it. The secrets are written masked.
fn form_of<V: SmsVendor>(py: Python<'_>, config_json: &str) -> PyResult<String> {
    let config: V::Config = read(config_json)?;
    written(&config, "the configuration").map_err(|failure| failure.raised(py))
}

/// What `json` writes, refused in its reader's words alone: as a value, so
/// that no place in the text is named.
pub(crate) fn read<C: DeserializeOwned>(json: &str) -> PyResult<C> {
    let refused = |error: serde_json::Error| PyValueError::new_err(error.to_string());
    let value: Value = serde_json::from_str(json).map_err(refused)?;
    serde_json::from_value(value).map_err(refused)
}

/// The JSON object `json` writes: a webhook's payload or a call's options.
pub(crate) fn object(json: &str, what: &str) -> PyResult<Map<String, Value>> {
    match serde_json::from_str::<Value>(json) {
        Ok(Value::Object(members)) => Ok(members),
        Ok(_) => Err(PyTypeError::new_err(format!("{what} must be a dict"))),
        Err(error) => Err(PyValueError::new_err(error.to_string())),
    }
}

/// The channel `channel_id` names.
pub(crate) fn channel(channel_id: &str) -> PyResult<ChannelId> {
    ChannelId::new(channel_id).map_err(|error| PyValueError::new_err(error.to_string()))
}

/// The entries of the SMS vendor named `vendor`.
fn entries(vendor: &str) -> PyResult<&'static SmsEntries> {
    let held = vendors::SMS_VENDORS.iter();
    #[cfg(feature = "testing")]
    let held = held.chain(std::iter::once(&super::testing_sms::SMS_VENDOR));
    let mut held = held;
    held.find(|entries| entries.name == vendor).ok_or_else(|| {
        PyValueError::new_err("the native module holds no SMS provider of that name")
    })
}

/// The secrets `secrets` maps by member, each opened here: a text, or what
/// holds one and gives it when asked, or `None`.
pub(crate) fn keys_of(secrets: &Bound<'_, PyDict>) -> PyResult<Keys> {
    let mut keys = Keys::new();
    for (name, secret) in secrets.iter() {
        keys.insert(name.extract()?, key_of(&secret)?);
    }
    Ok(keys)
}

/// The SMS provider of `vendor` that the configuration `config_json`
/// writes configures, with the secrets `secrets` maps by member and what
/// its class takes beside the configuration, `options_json`: the secrets
/// cross apart, never inside the JSON text.
#[pyfunction]
fn sms_provider(
    py: Python<'_>,
    vendor: &str,
    config_json: &str,
    secrets: &Bound<'_, PyDict>,
    options_json: &str,
) -> PyResult<PythonSmsProvider> {
    let entries = entries(vendor)?;
    guarded(py, entries.label, || {
        let options = object(options_json, "the options")?;
        (entries.provider)(py, config_json, &keys_of(secrets)?, &options, None)
    })
}

/// For the replay of the recorded cases, never for a host: the SMS
/// provider [`sms_provider`] builds, sending to `host:port`, a loopback
/// address, over plain HTTP.
#[pyfunction]
fn _sms_replaying(
    py: Python<'_>,
    vendor: &str,
    config_json: &str,
    secrets: &Bound<'_, PyDict>,
    options_json: &str,
    host: &str,
    port: u16,
) -> PyResult<PythonSmsProvider> {
    let entries = entries(vendor)?;
    let host: IpAddr = host
        .parse()
        .map_err(|_| PyValueError::new_err("a replay's fake is named by its IP address"))?;
    guarded(py, entries.label, || {
        let options = object(options_json, "the options")?;
        let fake = Some(SocketAddr::new(host, port));
        (entries.provider)(py, config_json, &keys_of(secrets)?, &options, fake)
    })
}

/// The JSON form of the configuration `config_json` writes for the SMS
/// vendor `vendor`, as [`form_of`] makes it.
#[pyfunction]
fn sms_config_form(py: Python<'_>, vendor: &str, config_json: &str) -> PyResult<String> {
    let entries = entries(vendor)?;
    guarded(py, entries.label, || (entries.form)(py, config_json))
}

/// The message the webhook `payload_json` brings on `channel_id`, as the
/// vendor's `parse_<vendor>_webhook` reads it, `options_json` holding its
/// keywords: the message's JSON form.
#[pyfunction]
fn sms_webhook(
    py: Python<'_>,
    vendor: &str,
    payload_json: &str,
    channel_id: &str,
    options_json: &str,
) -> PyResult<String> {
    let entries = entries(vendor)?;
    guarded(py, entries.label, || {
        let payload = object(payload_json, "payload")?;
        let options = object(options_json, "the options")?;
        let Some(read) = (entries.webhook)(&payload, &channel(channel_id)?, &options) else {
            return Err(PyValueError::new_err("the vendor has no webhook parser"));
        };
        let message = read.map_err(|error| raised(py, error, entries.label))?;
        written(&message, "the message").map_err(|failure| failure.raised(py))
    })
}

/// What the webhook `payload_json` says, normalized, as the vendor's
/// reader of a `WebhookMeta` reads it: its JSON form.
#[pyfunction]
fn sms_webhook_meta(py: Python<'_>, vendor: &str, payload_json: &str) -> PyResult<String> {
    let entries = entries(vendor)?;
    guarded(py, entries.label, || {
        let payload = object(payload_json, "payload")?;
        let read = (entries.webhook_meta)(&payload)
            .map_err(|error| raised(py, ChannelError::from(error), entries.label))?;
        written(&read, "the webhook's WebhookMeta").map_err(|failure| failure.raised(py))
    })
}

/// The names of the SMS vendors the module holds, in no order.
#[pyfunction]
fn sms_vendors() -> Vec<&'static str> {
    vendors::SMS_VENDORS
        .iter()
        .map(|entries| entries.name)
        .collect()
}

/// Adds the entries every SMS vendor gets to the native module.
pub(crate) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(sms_provider, module)?)?;
    module.add_function(wrap_pyfunction!(_sms_replaying, module)?)?;
    module.add_function(wrap_pyfunction!(sms_config_form, module)?)?;
    module.add_function(wrap_pyfunction!(sms_webhook, module)?)?;
    module.add_function(wrap_pyfunction!(sms_webhook_meta, module)?)?;
    module.add_function(wrap_pyfunction!(sms_vendors, module)?)?;
    module.add_class::<PythonSmsProvider>()
}

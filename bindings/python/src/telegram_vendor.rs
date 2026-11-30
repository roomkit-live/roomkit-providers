//! What a Telegram vendor gives the native module, and the entries every
//! Telegram vendor gets for it: as `rcs_vendor` does for the RCS ones,
//! whose readers of a call's arguments it shares.
//!
//! A Telegram vendor's module of `vendors` states its configuration, how
//! its provider is built from it, its webhook reader, and the names
//! `RoomKit` knows it by ([`TelegramVendor`]). Every entry Python calls is
//! written here once: the provider built from the JSON form of its
//! configuration, its secrets crossing apart and opened here, the provider
//! a replay drives, and the reader of a webhook by the vendor's name.

use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::PyDict;
use roomkit::ChannelError;
use roomkit::providers::telegram::TelegramProvider;
use roomkit_ai::ProviderError;
use roomkit_core::model::{ChannelId, InboundMessage, Metadata};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::errors::{Failure, guarded};
use super::provider::written;
use super::sms::raised;
use super::sms_vendor::{Keys, channel, keys_of, object, read};
use super::telegram::PythonTelegramProvider;
use super::vendors;

/// A Telegram vendor's own part: what its module of `vendors` writes.
pub(crate) trait TelegramVendor: 'static {
    /// The provider's configuration, read and written in the JSON form of
    /// its Python model.
    type Config: DeserializeOwned + Serialize;

    /// The provider.
    type Provider: TelegramProvider;

    /// The name the package asks for the vendor by, among Telegram
    /// vendors.
    const NAME: &'static str;

    /// The name `RoomKit` records the provider under, which its
    /// [`name`](TelegramProvider::name) must answer.
    const RECORDED_AS: &'static str;

    /// What the provider's failures carry as their provider.
    const LABEL: &'static str;

    /// `config` with its secrets, `keys`.
    fn keyed(config: Self::Config, keys: &Keys) -> Self::Config;

    /// The provider `config` configures.
    fn built(config: Self::Config) -> Result<Self::Provider, ProviderError>;

    /// `provider` as a replay of recorded cases drives it: sending to
    /// `fake`, a loopback address.
    fn replaying(
        provider: Self::Provider,
        fake: SocketAddr,
    ) -> Result<Self::Provider, ProviderError>;

    /// Python's `parse_telegram_webhook(payload, channel_id)`: the
    /// messages a webhook brings.
    ///
    /// # Errors
    ///
    /// What the vendor's reader refuses.
    fn webhook(
        payload: &Metadata,
        channel_id: &ChannelId,
    ) -> Result<Vec<InboundMessage>, ChannelError>;

    /// The platform API's method `method` of `provider` (Python's `get_me` to
    /// `get_file`), called with `arguments`, Python's keywords: what it
    /// gave, as JSON.
    fn api_call<'a>(
        provider: &'a Self::Provider,
        method: &'a str,
        arguments: &'a Metadata,
    ) -> Answering<'a>;

    /// Python's `download_file(file_path)`: the bytes, or `None`.
    fn download<'a>(provider: &'a Self::Provider, file_path: &'a str) -> Downloading<'a>;

    /// The vendor's reader `function` (Python's `parse_telegram_message`,
    /// `parse_telegram_update`, `parse_telegram_callback`, `entity_text`,
    /// `mentions_bot`), on `arguments`, Python's keywords: what it gave, as
    /// JSON.
    ///
    /// # Errors
    ///
    /// A reader the vendor does not have, or arguments it does not read.
    fn read(function: &str, arguments: &Metadata) -> Result<Value, ChannelError>;
}

/// What a method of the platform's API gives, as JSON, or the error it raised.
pub(crate) type Answering<'a> =
    Pin<Box<dyn Future<Output = Result<Value, ChannelError>> + Send + 'a>>;

/// What a download gives: the bytes, or `None`.
pub(crate) type Downloading<'a> = Pin<Box<dyn Future<Output = Option<Vec<u8>>> + Send + 'a>>;

/// The entries of one Telegram vendor, as the module looks them up by
/// name.
#[derive(Debug)]
pub(crate) struct TelegramEntries {
    name: &'static str,
    label: &'static str,
    provider: fn(Python<'_>, &str, &Keys, Option<SocketAddr>) -> PyResult<PythonTelegramProvider>,
    form: fn(Python<'_>, &str) -> PyResult<String>,
    webhook: fn(&Metadata, &ChannelId) -> Result<Vec<InboundMessage>, ChannelError>,
    read: fn(&str, &Metadata) -> Result<Value, ChannelError>,
}

impl TelegramEntries {
    /// The entries of the Telegram vendor `V`.
    pub(crate) const fn of<V: TelegramVendor>() -> Self {
        Self {
            name: V::NAME,
            label: V::LABEL,
            provider: provider_of::<V>,
            form: form_of::<V>,
            webhook: V::webhook,
            read: V::read,
        }
    }
}

/// The provider `config_json` configures, with the secrets `keys`, sending
/// to `fake` instead where it names one: for a replay.
fn provider_of<V: TelegramVendor>(
    py: Python<'_>,
    config_json: &str,
    keys: &Keys,
    fake: Option<SocketAddr>,
) -> PyResult<PythonTelegramProvider> {
    let config: V::Config = read(config_json)?;
    let built = V::built(V::keyed(config, keys));
    let built = match fake {
        Some(fake) => built.and_then(|provider| V::replaying(provider, fake)),
        None => built,
    };
    let provider = built.map_err(|error| Failure::from(error).raised(py))?;
    let held = PythonTelegramProvider::holding::<V>(provider);
    if held.name() == V::RECORDED_AS {
        Ok(held)
    } else {
        Err(Failure::misnamed(V::LABEL).raised(py))
    }
}

/// The configuration `config_json` writes, read and written back: the
/// secrets written masked.
fn form_of<V: TelegramVendor>(py: Python<'_>, config_json: &str) -> PyResult<String> {
    let config: V::Config = read(config_json)?;
    written(&config, "the configuration").map_err(|failure| failure.raised(py))
}

/// The entries of the Telegram vendor named `vendor`.
fn entries(vendor: &str) -> PyResult<&'static TelegramEntries> {
    let held = vendors::TELEGRAM_VENDORS.iter();
    #[cfg(feature = "testing")]
    let held = held.chain(std::iter::once(&super::testing_telegram::TELEGRAM_VENDOR));
    let mut held = held;
    held.find(|entries| entries.name == vendor).ok_or_else(|| {
        PyValueError::new_err("the native module holds no Telegram provider of that name")
    })
}

/// The Telegram provider of `vendor` that the configuration `config_json`
/// writes configures, with the secrets `secrets` maps by member: the
/// secrets cross apart, never inside the JSON text.
#[pyfunction]
fn telegram_provider(
    py: Python<'_>,
    vendor: &str,
    config_json: &str,
    secrets: &Bound<'_, PyDict>,
) -> PyResult<PythonTelegramProvider> {
    let entries = entries(vendor)?;
    guarded(py, entries.label, || {
        (entries.provider)(py, config_json, &keys_of(secrets)?, None)
    })
}

/// For the replay of the recorded cases, never for a host: the Telegram
/// provider [`telegram_provider`] builds, sending to `host:port`, a
/// loopback address, over plain HTTP.
#[pyfunction]
fn _telegram_replaying(
    py: Python<'_>,
    vendor: &str,
    config_json: &str,
    secrets: &Bound<'_, PyDict>,
    host: &str,
    port: u16,
) -> PyResult<PythonTelegramProvider> {
    let entries = entries(vendor)?;
    let host: IpAddr = host
        .parse()
        .map_err(|_| PyValueError::new_err("a replay's fake is named by its IP address"))?;
    guarded(py, entries.label, || {
        let fake = Some(SocketAddr::new(host, port));
        (entries.provider)(py, config_json, &keys_of(secrets)?, fake)
    })
}

/// The JSON form of the configuration `config_json` writes for the
/// Telegram vendor `vendor`, as [`form_of`] makes it.
#[pyfunction]
fn telegram_config_form(py: Python<'_>, vendor: &str, config_json: &str) -> PyResult<String> {
    let entries = entries(vendor)?;
    guarded(py, entries.label, || (entries.form)(py, config_json))
}

/// The messages the webhook `payload_json` brings on `channel_id`, as the
/// vendor's reader reads them: the list's JSON form.
#[pyfunction]
fn telegram_webhook(
    py: Python<'_>,
    vendor: &str,
    payload_json: &str,
    channel_id: &str,
) -> PyResult<String> {
    let entries = entries(vendor)?;
    guarded(py, entries.label, || {
        let payload = object(payload_json, "payload")?;
        let read = (entries.webhook)(&payload, &channel(channel_id)?);
        let messages = read.map_err(|error| raised(py, error, entries.label))?;
        written(&messages, "the messages").map_err(|failure| failure.raised(py))
    })
}

/// What the vendor's reader `function` gives of the keywords
/// `arguments_json` writes: its JSON form.
#[pyfunction]
fn telegram_read(
    py: Python<'_>,
    vendor: &str,
    function: &str,
    arguments_json: &str,
) -> PyResult<String> {
    let entries = entries(vendor)?;
    guarded(py, entries.label, || {
        let arguments = object(arguments_json, "arguments")?;
        let read = (entries.read)(function, &arguments);
        let answer = read.map_err(|error| raised(py, error, entries.label))?;
        written(&answer, "the answer").map_err(|failure| failure.raised(py))
    })
}

/// The names of the Telegram vendors the module holds, in no order.
#[pyfunction]
fn telegram_vendors() -> Vec<&'static str> {
    vendors::TELEGRAM_VENDORS
        .iter()
        .map(|entries| entries.name)
        .collect()
}

/// Adds the entries every Telegram vendor gets to the native module.
pub(crate) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(telegram_provider, module)?)?;
    module.add_function(wrap_pyfunction!(_telegram_replaying, module)?)?;
    module.add_function(wrap_pyfunction!(telegram_config_form, module)?)?;
    module.add_function(wrap_pyfunction!(telegram_webhook, module)?)?;
    module.add_function(wrap_pyfunction!(telegram_read, module)?)?;
    module.add_function(wrap_pyfunction!(telegram_vendors, module)?)?;
    module.add_class::<PythonTelegramProvider>()
}

//! What a Messenger vendor gives the native module, and the entries every
//! Messenger vendor gets for it: as `rcs_vendor` does for the RCS ones,
//! whose readers of a call's arguments it shares.
//!
//! A Messenger vendor's module of `vendors` states its configuration, how
//! its provider is built from it, its webhook reader, and the names
//! `RoomKit` knows it by ([`MessengerVendor`]). Every entry Python calls is
//! written here once: the provider built from the JSON form of its
//! configuration, its secrets crossing apart and opened here, the provider
//! a replay drives, and the reader of a webhook by the vendor's name.

use std::net::{IpAddr, SocketAddr};

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::PyDict;
use roomkit::ChannelError;
use roomkit::providers::messenger::MessengerProvider;
use roomkit_ai::ProviderError;
use roomkit_core::model::{ChannelId, InboundMessage, Metadata};
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::errors::{Failure, guarded};
use super::messenger::PythonMessengerProvider;
use super::provider::written;
use super::sms::raised;
use super::sms_vendor::{Keys, channel, keys_of, object, read};
use super::vendors;

/// A Messenger vendor's own part: what its module of `vendors` writes.
pub(crate) trait MessengerVendor: 'static {
    /// The provider's configuration, read and written in the JSON form of
    /// its Python model.
    type Config: DeserializeOwned + Serialize;

    /// The provider.
    type Provider: MessengerProvider;

    /// The name the package asks for the vendor by, among Messenger
    /// vendors.
    const NAME: &'static str;

    /// The name `RoomKit` records the provider under, which its
    /// [`name`](MessengerProvider::name) must answer.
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

    /// Python's `parse_messenger_webhook(payload, channel_id)`: the
    /// messages a webhook brings.
    ///
    /// # Errors
    ///
    /// What the vendor's reader refuses.
    fn webhook(
        payload: &Metadata,
        channel_id: &ChannelId,
    ) -> Result<Vec<InboundMessage>, ChannelError>;
}

/// The entries of one Messenger vendor, as the module looks them up by
/// name.
#[derive(Debug)]
pub(crate) struct MessengerEntries {
    name: &'static str,
    label: &'static str,
    provider: fn(Python<'_>, &str, &Keys, Option<SocketAddr>) -> PyResult<PythonMessengerProvider>,
    form: fn(Python<'_>, &str) -> PyResult<String>,
    webhook: fn(&Metadata, &ChannelId) -> Result<Vec<InboundMessage>, ChannelError>,
}

impl MessengerEntries {
    /// The entries of the Messenger vendor `V`.
    pub(crate) const fn of<V: MessengerVendor>() -> Self {
        Self {
            name: V::NAME,
            label: V::LABEL,
            provider: provider_of::<V>,
            form: form_of::<V>,
            webhook: V::webhook,
        }
    }
}

/// The provider `config_json` configures, with the secrets `keys`, sending
/// to `fake` instead where it names one: for a replay.
fn provider_of<V: MessengerVendor>(
    py: Python<'_>,
    config_json: &str,
    keys: &Keys,
    fake: Option<SocketAddr>,
) -> PyResult<PythonMessengerProvider> {
    let config: V::Config = read(config_json)?;
    let built = V::built(V::keyed(config, keys));
    let built = match fake {
        Some(fake) => built.and_then(|provider| V::replaying(provider, fake)),
        None => built,
    };
    let provider = built.map_err(|error| Failure::from(error).raised(py))?;
    let held = PythonMessengerProvider::holding::<V>(provider);
    if held.name() == V::RECORDED_AS {
        Ok(held)
    } else {
        Err(Failure::misnamed(V::LABEL).raised(py))
    }
}

/// The configuration `config_json` writes, read and written back: the
/// secrets written masked.
fn form_of<V: MessengerVendor>(py: Python<'_>, config_json: &str) -> PyResult<String> {
    let config: V::Config = read(config_json)?;
    written(&config, "the configuration").map_err(|failure| failure.raised(py))
}

/// The entries of the Messenger vendor named `vendor`.
fn entries(vendor: &str) -> PyResult<&'static MessengerEntries> {
    let held = vendors::MESSENGER_VENDORS.iter();
    #[cfg(feature = "testing")]
    let held = held.chain(std::iter::once(&super::testing_messenger::MESSENGER_VENDOR));
    let mut held = held;
    held.find(|entries| entries.name == vendor).ok_or_else(|| {
        PyValueError::new_err("the native module holds no Messenger provider of that name")
    })
}

/// The Messenger provider of `vendor` that the configuration `config_json`
/// writes configures, with the secrets `secrets` maps by member: the
/// secrets cross apart, never inside the JSON text.
#[pyfunction]
fn messenger_provider(
    py: Python<'_>,
    vendor: &str,
    config_json: &str,
    secrets: &Bound<'_, PyDict>,
) -> PyResult<PythonMessengerProvider> {
    let entries = entries(vendor)?;
    guarded(py, entries.label, || {
        (entries.provider)(py, config_json, &keys_of(secrets)?, None)
    })
}

/// For the replay of the recorded cases, never for a host: the Messenger
/// provider [`messenger_provider`] builds, sending to `host:port`, a
/// loopback address, over plain HTTP.
#[pyfunction]
fn _messenger_replaying(
    py: Python<'_>,
    vendor: &str,
    config_json: &str,
    secrets: &Bound<'_, PyDict>,
    host: &str,
    port: u16,
) -> PyResult<PythonMessengerProvider> {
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
/// Messenger vendor `vendor`, as [`form_of`] makes it.
#[pyfunction]
fn messenger_config_form(py: Python<'_>, vendor: &str, config_json: &str) -> PyResult<String> {
    let entries = entries(vendor)?;
    guarded(py, entries.label, || (entries.form)(py, config_json))
}

/// The messages the webhook `payload_json` brings on `channel_id`, as the
/// vendor's reader reads them: the list's JSON form.
#[pyfunction]
fn messenger_webhook(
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

/// The names of the Messenger vendors the module holds, in no order.
#[pyfunction]
fn messenger_vendors() -> Vec<&'static str> {
    vendors::MESSENGER_VENDORS
        .iter()
        .map(|entries| entries.name)
        .collect()
}

/// Adds the entries every Messenger vendor gets to the native module.
pub(crate) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(messenger_provider, module)?)?;
    module.add_function(wrap_pyfunction!(_messenger_replaying, module)?)?;
    module.add_function(wrap_pyfunction!(messenger_config_form, module)?)?;
    module.add_function(wrap_pyfunction!(messenger_webhook, module)?)?;
    module.add_function(wrap_pyfunction!(messenger_vendors, module)?)?;
    module.add_class::<PythonMessengerProvider>()
}

//! What an RCS vendor gives the native module, and the entries every RCS
//! vendor gets for it: as `sms_vendor` does for the SMS ones, whose readers
//! of a call's arguments it shares.
//!
//! An RCS vendor's module of `vendors` states its configuration, how its
//! provider is built from it and from what its Python class takes beside
//! it, how its signature check reads the arguments of Python's, its webhook
//! reader, and the names `RoomKit` knows it by ([`RcsVendor`]). Every entry
//! Python calls is written here once: the provider built from the JSON form
//! of its configuration, its secrets crossing apart and opened here, the
//! provider a replay drives, and the reader of a webhook by the vendor's
//! name.

use std::net::{IpAddr, SocketAddr};

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::PyDict;
use roomkit::ChannelError;
use roomkit::providers::rcs::{RcsProvider, VerifySignatureOptions};
use roomkit_ai::ProviderError;
use roomkit_core::model::{ChannelId, InboundMessage, Metadata};
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::errors::{Failure, guarded};
use super::provider::written;
use super::rcs::PythonRcsProvider;
use super::sms::raised;
use super::sms_vendor::{Keys, Options, channel, keys_of, object, read, text_option};
use super::vendors;

/// An RCS vendor's own part: what its module of `vendors` writes.
pub(crate) trait RcsVendor: 'static {
    /// The provider's configuration, read and written in the JSON form of
    /// its Python model.
    type Config: DeserializeOwned + Serialize;

    /// The provider.
    type Provider: RcsProvider;

    /// The name the package asks for the vendor by, among RCS vendors.
    const NAME: &'static str;

    /// The name `RoomKit` records the provider under, which its
    /// [`name`](RcsProvider::name) must answer.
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

    /// Python's `parse_<vendor>_rcs_webhook(payload, channel_id, ...)`,
    /// `options` holding its keywords.
    ///
    /// # Errors
    ///
    /// What the vendor's reader refuses.
    fn webhook(
        payload: &Metadata,
        channel_id: &ChannelId,
        options: &Options,
    ) -> Result<InboundMessage, ChannelError>;
}

/// The entries of one RCS vendor, as the module looks them up by name.
#[derive(Debug)]
pub(crate) struct RcsEntries {
    name: &'static str,
    label: &'static str,
    provider:
        fn(Python<'_>, &str, &Keys, &Options, Option<SocketAddr>) -> PyResult<PythonRcsProvider>,
    form: fn(Python<'_>, &str) -> PyResult<String>,
    webhook: fn(&Metadata, &ChannelId, &Options) -> Result<InboundMessage, ChannelError>,
}

impl RcsEntries {
    /// The entries of the RCS vendor `V`.
    pub(crate) const fn of<V: RcsVendor>() -> Self {
        Self {
            name: V::NAME,
            label: V::LABEL,
            provider: provider_of::<V>,
            form: form_of::<V>,
            webhook: V::webhook,
        }
    }
}

/// The provider `config_json` configures, with the secrets `keys` and what
/// the class takes beside, `options`, sending to `fake` instead where it
/// names one: for a replay.
fn provider_of<V: RcsVendor>(
    py: Python<'_>,
    config_json: &str,
    keys: &Keys,
    options: &Options,
    fake: Option<SocketAddr>,
) -> PyResult<PythonRcsProvider> {
    let config: V::Config = read(config_json)?;
    let config = V::keyed(config, keys);
    let built = V::built(config, options);
    let built = match fake {
        Some(fake) => built.and_then(|provider| V::replaying(provider, fake)),
        None => built,
    };
    let provider = built.map_err(|error| Failure::from(error).raised(py))?;
    let held = PythonRcsProvider::holding::<V>(provider);
    if held.name() == V::RECORDED_AS {
        Ok(held)
    } else {
        Err(Failure::misnamed(V::LABEL).raised(py))
    }
}

/// The configuration `config_json` writes, read and written back, as an SMS
/// vendor's is: the secrets written masked.
fn form_of<V: RcsVendor>(py: Python<'_>, config_json: &str) -> PyResult<String> {
    let config: V::Config = read(config_json)?;
    written(&config, "the configuration").map_err(|failure| failure.raised(py))
}

/// The entries of the RCS vendor named `vendor`.
fn entries(vendor: &str) -> PyResult<&'static RcsEntries> {
    let held = vendors::RCS_VENDORS.iter();
    #[cfg(feature = "testing")]
    let held = held.chain(std::iter::once(&super::testing_rcs::RCS_VENDOR));
    let mut held = held;
    held.find(|entries| entries.name == vendor).ok_or_else(|| {
        PyValueError::new_err("the native module holds no RCS provider of that name")
    })
}

/// The RCS provider of `vendor` that the configuration `config_json`
/// writes configures, with the secrets `secrets` maps by member and what
/// its class takes beside the configuration, `options_json`: the secrets
/// cross apart, never inside the JSON text.
#[pyfunction]
fn rcs_provider(
    py: Python<'_>,
    vendor: &str,
    config_json: &str,
    secrets: &Bound<'_, PyDict>,
    options_json: &str,
) -> PyResult<PythonRcsProvider> {
    let entries = entries(vendor)?;
    guarded(py, entries.label, || {
        let options = object(options_json, "the options")?;
        (entries.provider)(py, config_json, &keys_of(secrets)?, &options, None)
    })
}

/// For the replay of the recorded cases, never for a host: the RCS
/// provider [`rcs_provider`] builds, sending to `host:port`, a loopback
/// address, over plain HTTP.
#[pyfunction]
fn _rcs_replaying(
    py: Python<'_>,
    vendor: &str,
    config_json: &str,
    secrets: &Bound<'_, PyDict>,
    options_json: &str,
    host: &str,
    port: u16,
) -> PyResult<PythonRcsProvider> {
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

/// The JSON form of the configuration `config_json` writes for the RCS
/// vendor `vendor`, as [`form_of`] makes it.
#[pyfunction]
fn rcs_config_form(py: Python<'_>, vendor: &str, config_json: &str) -> PyResult<String> {
    let entries = entries(vendor)?;
    guarded(py, entries.label, || (entries.form)(py, config_json))
}

/// The message the webhook `payload_json` brings on `channel_id`, as the
/// vendor's `parse_<vendor>_rcs_webhook` reads it, `options_json` holding
/// its keywords: the message's JSON form.
#[pyfunction]
fn rcs_webhook(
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
        let read = (entries.webhook)(&payload, &channel(channel_id)?, &options);
        let message = read.map_err(|error| raised(py, error, entries.label))?;
        written(&message, "the message").map_err(|failure| failure.raised(py))
    })
}

/// The names of the RCS vendors the module holds, in no order.
#[pyfunction]
fn rcs_vendors() -> Vec<&'static str> {
    vendors::RCS_VENDORS
        .iter()
        .map(|entries| entries.name)
        .collect()
}

/// Adds the entries every RCS vendor gets to the native module.
pub(crate) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(rcs_provider, module)?)?;
    module.add_function(wrap_pyfunction!(_rcs_replaying, module)?)?;
    module.add_function(wrap_pyfunction!(rcs_config_form, module)?)?;
    module.add_function(wrap_pyfunction!(rcs_webhook, module)?)?;
    module.add_function(wrap_pyfunction!(rcs_vendors, module)?)?;
    module.add_class::<PythonRcsProvider>()
}

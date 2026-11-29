//! What an email vendor gives the native module, and the entries every
//! email vendor gets for it: as `image_vendor` does for the image ones.
//!
//! An email vendor's module of `vendors` states its configuration, how its
//! provider is built from it, and the names `RoomKit` knows it by
//! ([`EmailVendor`]). Every entry Python calls is written here once: the
//! provider built from the JSON form of its configuration, the key crossing
//! apart and opened here, and the provider a replay drives.

use std::net::{IpAddr, SocketAddr};

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use roomkit::providers::email::EmailProvider;
use roomkit_ai::ProviderError;
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::email::PythonEmailProvider;
use super::errors::{Failure, guarded};
use super::provider::written;
use super::vendor::key_of;
use super::vendors;

/// An email vendor's own part: what its module of `vendors` writes.
pub(crate) trait EmailVendor: 'static {
    /// The provider's configuration, read and written in the JSON form of
    /// its Python model.
    type Config: DeserializeOwned + Serialize;

    /// The provider.
    type Provider: EmailProvider;

    /// The name the package asks for the vendor by, among email vendors.
    const NAME: &'static str;

    /// The name `RoomKit` records the provider under, which its
    /// [`name`](EmailProvider::name) must answer.
    const RECORDED_AS: &'static str;

    /// What the provider's failures carry as their provider.
    const LABEL: &'static str;

    /// `config` with `key` as its key: the key crosses apart from the JSON
    /// form, which writes it masked.
    fn keyed(config: Self::Config, key: Option<String>) -> Self::Config;

    /// The provider `config` configures.
    fn built(config: Self::Config) -> Result<Self::Provider, ProviderError>;

    /// `provider` as a replay of recorded cases drives it: sending to
    /// `fake`, a loopback address.
    fn replaying(
        provider: Self::Provider,
        fake: SocketAddr,
    ) -> Result<Self::Provider, ProviderError>;
}

/// The entries of one email vendor, as the module looks them up by name.
#[derive(Debug)]
pub(crate) struct EmailEntries {
    name: &'static str,
    label: &'static str,
    provider:
        fn(Python<'_>, &str, Option<String>, Option<SocketAddr>) -> PyResult<PythonEmailProvider>,
    form: fn(Python<'_>, &str) -> PyResult<String>,
}

impl EmailEntries {
    /// The entries of the email vendor `V`.
    pub(crate) const fn of<V: EmailVendor>() -> Self {
        Self {
            name: V::NAME,
            label: V::LABEL,
            provider: provider_of::<V>,
            form: form_of::<V>,
        }
    }
}

/// The provider `config_json` configures, with the key `key`, sending to
/// `fake` instead where it names one: for a replay.
fn provider_of<V: EmailVendor>(
    py: Python<'_>,
    config_json: &str,
    key: Option<String>,
    fake: Option<SocketAddr>,
) -> PyResult<PythonEmailProvider> {
    let config: V::Config = read(config_json)?;
    let config = V::keyed(config, key);
    let built = V::built(config);
    let built = match fake {
        Some(fake) => built.and_then(|provider| V::replaying(provider, fake)),
        None => built,
    };
    let provider = built.map_err(|error| Failure::from(error).raised(py))?;
    let held = PythonEmailProvider::holding(provider, V::LABEL);
    if held.name() == V::RECORDED_AS {
        Ok(held)
    } else {
        Err(Failure::misnamed(V::LABEL).raised(py))
    }
}

/// The configuration `config_json` writes, read and written back: what
/// the reader refuses is a `ValueError`, a member left out takes its
/// default, a base URL is checked and written as Python's validator writes
/// it. The key is written masked.
fn form_of<V: EmailVendor>(py: Python<'_>, config_json: &str) -> PyResult<String> {
    let config: V::Config = read(config_json)?;
    written(&config, "the configuration").map_err(|failure| failure.raised(py))
}

/// The JSON form of the configuration `config_json` writes for the email
/// vendor `vendor`, as [`form_of`] makes it: an email vendor's
/// configuration is read by the email entries alone, a vendor of another
/// kind being free to hold the same name.
#[pyfunction]
fn email_config_form(py: Python<'_>, vendor: &str, config_json: &str) -> PyResult<String> {
    let entries = entries(vendor)?;
    guarded(py, entries.label, || (entries.form)(py, config_json))
}

/// The configuration `config_json` writes, refused in its reader's words
/// alone: as a value, so that no place in the text is named.
fn read<C: DeserializeOwned>(config_json: &str) -> PyResult<C> {
    let refused = |error: serde_json::Error| PyValueError::new_err(error.to_string());
    let value: serde_json::Value = serde_json::from_str(config_json).map_err(refused)?;
    serde_json::from_value(value).map_err(refused)
}

/// The entries of the email vendor named `vendor`.
fn entries(vendor: &str) -> PyResult<&'static EmailEntries> {
    let held = vendors::EMAIL_VENDORS.iter();
    #[cfg(feature = "testing")]
    let held = held.chain(std::iter::once(&super::testing_email::EMAIL_VENDOR));
    let mut held = held;
    held.find(|entries| entries.name == vendor).ok_or_else(|| {
        PyValueError::new_err("the native module holds no email provider of that name")
    })
}

/// The email provider of `vendor` that the configuration `config_json`
/// writes configures, with the key `api_key` holds: the key crosses apart,
/// never inside the JSON text.
#[pyfunction]
fn email_provider(
    py: Python<'_>,
    vendor: &str,
    config_json: &str,
    api_key: &Bound<'_, PyAny>,
) -> PyResult<PythonEmailProvider> {
    let entries = entries(vendor)?;
    guarded(py, entries.label, || {
        (entries.provider)(py, config_json, key_of(api_key)?, None)
    })
}

/// For the replay of the recorded cases, never for a host: the email
/// provider [`email_provider`] builds, sending to `host:port`, a loopback
/// address, over plain HTTP.
#[pyfunction]
fn _email_replaying(
    py: Python<'_>,
    vendor: &str,
    config_json: &str,
    api_key: &Bound<'_, PyAny>,
    host: &str,
    port: u16,
) -> PyResult<PythonEmailProvider> {
    let entries = entries(vendor)?;
    let host: IpAddr = host
        .parse()
        .map_err(|_| PyValueError::new_err("a replay's fake is named by its IP address"))?;
    guarded(py, entries.label, || {
        let fake = SocketAddr::new(host, port);
        (entries.provider)(py, config_json, key_of(api_key)?, Some(fake))
    })
}

/// Adds the entries every email vendor gets to the native module.
pub(crate) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(email_provider, module)?)?;
    module.add_function(wrap_pyfunction!(_email_replaying, module)?)?;
    module.add_function(wrap_pyfunction!(email_config_form, module)?)?;
    module.add_class::<PythonEmailProvider>()
}

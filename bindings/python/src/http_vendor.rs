//! What an HTTP webhook vendor gives the native module, and the entries
//! every HTTP vendor gets for it: as `messenger_vendor` does for the
//! Messenger ones, whose readers of a call's arguments it shares.
//!
//! An HTTP vendor's module of `vendors` states its configuration, how its
//! provider is built from it and how it posts a body, its webhook reader,
//! and the names `RoomKit` knows it by ([`HttpVendor`]). The package builds
//! what a send posts, the body and its headers, so that a Python subclass
//! shapes it as RoomKit's does; the provider posts it and reads the answer.
//!
//! A configuration's URL names a public destination, checked when it is
//! read: its name is resolved by the system's resolver, or, for a replay of
//! recorded cases, from the table the cases were captured with.

use std::collections::BTreeMap;
use std::future::Future;
use std::net::{IpAddr, SocketAddr};

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::PyDict;
use roomkit::ChannelError;
use roomkit::providers::http::HttpProvider;
use roomkit_ai::ProviderError;
use roomkit_core::model::{ChannelId, InboundMessage, Metadata, ProviderResult};
use serde::Serialize;
use serde_json::Value;

use super::errors::{Failure, guarded};
use super::http::PythonHttpProvider;
use super::provider::written;
use super::sms::raised;
use super::sms_vendor::{Keys, channel, keys_of, object, read};
use super::vendors;

/// A resolver of names: the addresses it gives a host, at a port. A replay
/// resolves from its table where a host resolves with the system's.
pub(crate) type Resolve<'a> = &'a dyn Fn(&str, u16) -> Vec<IpAddr>;

/// An HTTP vendor's own part: what its module of `vendors` writes.
pub(crate) trait HttpVendor: 'static {
    /// The provider's configuration, written in the JSON form of its
    /// Python model.
    type Config: Serialize;

    /// The provider.
    type Provider: HttpProvider;

    /// The name the package asks for the vendor by, among HTTP vendors.
    const NAME: &'static str;

    /// The name `RoomKit` records the provider under, which its
    /// [`name`](HttpProvider::name) must answer.
    const RECORDED_AS: &'static str;

    /// What the provider's failures carry as their provider.
    const LABEL: &'static str;

    /// The configuration `form`, its JSON form, writes, its URL checked as
    /// Python's validator checks it, the names resolved by `resolve`, or by
    /// the system's resolver where it is none.
    ///
    /// # Errors
    ///
    /// What the configuration refuses, in its words.
    fn read(form: &Value, resolve: Option<Resolve<'_>>) -> Result<Self::Config, String>;

    /// `config` with its secrets, `keys`.
    fn keyed(config: Self::Config, keys: &Keys) -> Self::Config;

    /// The provider `config` configures, its URL checked again, the names
    /// resolved as [`read`](Self::read) resolves them.
    fn built(
        config: Self::Config,
        resolve: Option<Resolve<'_>>,
        transport: bool,
    ) -> Result<Self::Provider, ProviderError>;

    /// `provider` as a replay of recorded cases drives it: sending to
    /// `fake`, a loopback address.
    fn replaying(
        provider: Self::Provider,
        fake: SocketAddr,
    ) -> Result<Self::Provider, ProviderError>;

    /// Posts `body` with `headers`, as the package built them, and reads the
    /// answer: every outcome is a result.
    fn post<'a>(
        provider: &'a Self::Provider,
        body: &'a str,
        headers: &'a [(String, String)],
    ) -> impl Future<Output = ProviderResult> + Send + 'a;

    /// Python's `parse_http_webhook(payload, channel_id)`: the message a
    /// webhook brings.
    ///
    /// # Errors
    ///
    /// What the vendor's reader refuses.
    fn webhook(payload: &Metadata, channel_id: &ChannelId) -> Result<InboundMessage, ChannelError>;
}

/// What a replay resolves names from: what the capture's resolver gave
/// each, none for a name with no answer. A name the table does not hold
/// resolves to nothing.
#[derive(Debug, Default)]
struct Answers(BTreeMap<String, Option<Vec<IpAddr>>>);

impl Answers {
    /// The table `answers_json` writes.
    fn read(answers_json: &str) -> PyResult<Self> {
        let refused = |error: serde_json::Error| PyValueError::new_err(error.to_string());
        serde_json::from_str(answers_json)
            .map(Self)
            .map_err(refused)
    }

    /// The resolver of the table: the addresses it gives a host.
    fn resolver(&self) -> impl Fn(&str, u16) -> Vec<IpAddr> + '_ {
        |host, _port| self.0.get(host).cloned().flatten().unwrap_or_default()
    }
}

/// How a replay builds a provider: its names resolved from a table, and
/// its requests sent to a loopback address.
#[derive(Debug)]
struct Replay {
    answers: Answers,
    fake: SocketAddr,
}

/// The entries of one HTTP vendor, as the module looks them up by name.
#[derive(Debug)]
pub(crate) struct HttpEntries {
    name: &'static str,
    label: &'static str,
    provider: fn(Python<'_>, &str, &Keys, Option<&Replay>, bool) -> PyResult<PythonHttpProvider>,
    form: fn(Python<'_>, &str, Option<&Answers>) -> PyResult<String>,
    webhook: fn(&Metadata, &ChannelId) -> Result<InboundMessage, ChannelError>,
}

impl HttpEntries {
    /// The entries of the HTTP vendor `V`.
    pub(crate) const fn of<V: HttpVendor>() -> Self {
        Self {
            name: V::NAME,
            label: V::LABEL,
            provider: provider_of::<V>,
            form: form_of::<V>,
            webhook: V::webhook,
        }
    }
}

/// The configuration `config_json` writes, its names resolved from
/// `answers` where there is a table.
fn config_of<V: HttpVendor>(config_json: &str, answers: Option<&Answers>) -> PyResult<V::Config> {
    let form: Value = read(config_json)?;
    let resolving = answers.map(Answers::resolver);
    V::read(&form, resolving.as_ref().map(as_resolve)).map_err(PyValueError::new_err)
}

/// `resolver` as the vendor is handed one.
fn as_resolve(resolver: &impl Fn(&str, u16) -> Vec<IpAddr>) -> Resolve<'_> {
    resolver
}

/// The provider `config_json` configures, with the secrets `keys`, built
/// and sent as `replay` asks where there is one.
fn provider_of<V: HttpVendor>(
    py: Python<'_>,
    config_json: &str,
    keys: &Keys,
    replay: Option<&Replay>,
    transport: bool,
) -> PyResult<PythonHttpProvider> {
    let answers = replay.map(|replay| &replay.answers);
    let config = V::keyed(config_of::<V>(config_json, answers)?, keys);
    let resolving = answers.map(Answers::resolver);
    let built = V::built(config, resolving.as_ref().map(as_resolve), transport);
    let built = match replay {
        Some(replay) => built.and_then(|provider| V::replaying(provider, replay.fake)),
        None => built,
    };
    let provider = built.map_err(|error| Failure::from(error).raised(py))?;
    let held = PythonHttpProvider::holding::<V>(provider);
    if held.name() == V::RECORDED_AS {
        Ok(held)
    } else {
        Err(Failure::misnamed(V::LABEL).raised(py))
    }
}

/// The configuration `config_json` writes, read and written back: the
/// secret written masked.
fn form_of<V: HttpVendor>(
    py: Python<'_>,
    config_json: &str,
    answers: Option<&Answers>,
) -> PyResult<String> {
    let config = config_of::<V>(config_json, answers)?;
    written(&config, "the configuration").map_err(|failure| failure.raised(py))
}

/// The entries of the HTTP vendor named `vendor`.
fn entries(vendor: &str) -> PyResult<&'static HttpEntries> {
    let mut held = vendors::HTTP_VENDORS.iter();
    held.find(|entries| entries.name == vendor).ok_or_else(|| {
        PyValueError::new_err("the native module holds no HTTP provider of that name")
    })
}

/// The HTTP provider of `vendor` that the configuration `config_json`
/// writes configures, with the secrets `secrets` maps by member: the
/// secrets cross apart, never inside the JSON text.
#[pyfunction(signature = (vendor, config_json, secrets, transport=false))]
fn http_provider(
    py: Python<'_>,
    vendor: &str,
    config_json: &str,
    secrets: &Bound<'_, PyDict>,
    transport: bool,
) -> PyResult<PythonHttpProvider> {
    let entries = entries(vendor)?;
    guarded(py, entries.label, || {
        (entries.provider)(py, config_json, &keys_of(secrets)?, None, transport)
    })
}

/// For the replay of the recorded cases, never for a host: the HTTP
/// provider [`http_provider`] builds, its URL's name resolved from the table
/// `answers_json` writes, sending to `host:port`, a loopback address, over
/// plain HTTP.
#[pyfunction]
fn _http_replaying(
    py: Python<'_>,
    vendor: &str,
    config_json: &str,
    secrets: &Bound<'_, PyDict>,
    answers_json: &str,
    host: &str,
    port: u16,
) -> PyResult<PythonHttpProvider> {
    let entries = entries(vendor)?;
    let host: IpAddr = host
        .parse()
        .map_err(|_| PyValueError::new_err("a replay's fake is named by its IP address"))?;
    guarded(py, entries.label, || {
        let replay = Replay {
            answers: Answers::read(answers_json)?,
            fake: SocketAddr::new(host, port),
        };
        (entries.provider)(py, config_json, &keys_of(secrets)?, Some(&replay), false)
    })
}

/// The JSON form of the configuration `config_json` writes for the HTTP
/// vendor `vendor`, as [`form_of`] makes it: its URL checked.
#[pyfunction]
fn http_config_form(py: Python<'_>, vendor: &str, config_json: &str) -> PyResult<String> {
    let entries = entries(vendor)?;
    guarded(py, entries.label, || (entries.form)(py, config_json, None))
}

/// For the replay of the recorded cases, never for a host: the form
/// [`http_config_form`] makes, its URL's name resolved from the table
/// `answers_json` writes.
#[pyfunction]
fn _http_config_form_replaying(
    py: Python<'_>,
    vendor: &str,
    config_json: &str,
    answers_json: &str,
) -> PyResult<String> {
    let entries = entries(vendor)?;
    guarded(py, entries.label, || {
        let answers = Answers::read(answers_json)?;
        (entries.form)(py, config_json, Some(&answers))
    })
}

/// The message the webhook `payload_json` brings on `channel_id`, as the
/// vendor's reader reads it: its JSON form.
#[pyfunction]
fn http_webhook(
    py: Python<'_>,
    vendor: &str,
    payload_json: &str,
    channel_id: &str,
) -> PyResult<String> {
    let entries = entries(vendor)?;
    guarded(py, entries.label, || {
        let payload = object(payload_json, "payload")?;
        let read = (entries.webhook)(&payload, &channel(channel_id)?);
        let message = read.map_err(|error| raised(py, error, entries.label))?;
        written(&message, "the message").map_err(|failure| failure.raised(py))
    })
}

/// The names of the HTTP vendors the module holds, in no order.
#[pyfunction]
fn http_vendors() -> Vec<&'static str> {
    vendors::HTTP_VENDORS
        .iter()
        .map(|entries| entries.name)
        .collect()
}

/// Adds the entries every HTTP vendor gets to the native module.
pub(crate) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(http_provider, module)?)?;
    module.add_function(wrap_pyfunction!(_http_replaying, module)?)?;
    module.add_function(wrap_pyfunction!(http_config_form, module)?)?;
    module.add_function(wrap_pyfunction!(_http_config_form_replaying, module)?)?;
    module.add_function(wrap_pyfunction!(http_webhook, module)?)?;
    module.add_function(wrap_pyfunction!(http_vendors, module)?)?;
    module.add_class::<PythonHttpProvider>()
}

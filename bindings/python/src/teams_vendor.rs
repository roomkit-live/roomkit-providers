//! What a Teams vendor gives the native module, and the entries every Teams
//! vendor gets for it: as `messenger_vendor` does for the Messenger ones.
//!
//! A Teams vendor's module of `vendors` states its configuration, how its
//! provider is built from it, the calls the package's provider sequences
//! around the store it keeps in Python, its readers of an activity, and the
//! names `RoomKit` knows it by ([`TeamsVendor`]). Every entry Python calls
//! is written here once: the provider built from the JSON form of its
//! configuration, its secrets crossing apart and opened here, the provider
//! a replay drives, and the readers by the vendor's name.

use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::PyDict;
use roomkit::ChannelError;
use roomkit::providers::teams::TeamsProvider;
use roomkit_ai::ProviderError;
use roomkit_core::model::{ChannelId, InboundMessage, Metadata, ProviderResult, RoomEvent};
use roomkit_providers_client::ReplayWaits;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::errors::{Failure, guarded};
use super::provider::written;
use super::sms::raised;
use super::sms_vendor::{Keys, channel, keys_of, object};
use super::teams::{PythonTeamsProvider, exception_of};
use super::vendors;

/// A future of what a provider's call gave.
pub(crate) type Called<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A conversation and its reference.
pub(crate) type Kept = (String, Metadata);

/// A Teams vendor's own part: what its module of `vendors` writes.
pub(crate) trait TeamsVendor: 'static {
    /// The provider's configuration, read and written in the JSON form of
    /// its Python model.
    type Config: DeserializeOwned + Serialize;

    /// The provider.
    type Provider: TeamsProvider;

    /// The name the package asks for the vendor by, among Teams vendors.
    const NAME: &'static str;

    /// The name `RoomKit` records the provider under, which its
    /// [`name`](TeamsProvider::name) must answer.
    const RECORDED_AS: &'static str;

    /// What the provider's failures carry as their provider.
    const LABEL: &'static str;

    /// `config` with its secrets, `keys`.
    fn keyed(config: Self::Config, keys: &Keys) -> Self::Config;

    /// The provider `config` configures.
    fn built(config: Self::Config) -> Result<Self::Provider, ProviderError>;

    /// `provider` as a replay of recorded cases drives it: Microsoft's
    /// endpoints at `fake`, a loopback address, its clock at `clock`, its
    /// waits kept.
    fn replaying(
        provider: Self::Provider,
        fake: SocketAddr,
        clock: f64,
    ) -> Result<(Self::Provider, ReplayWaits), ProviderError>;

    /// Whether `signature` authenticates `payload`: the vendor's check,
    /// which may block while it fetches what it checks against.
    fn verified(provider: &Self::Provider, payload: &[u8], signature: &str) -> bool;

    /// The conversation `activity` is in and the reference the store keeps
    /// of it; none for an activity whose conversation names no id.
    ///
    /// # Errors
    ///
    /// What Python raises of an activity its SDK cannot read.
    fn reference_of(activity: &Metadata) -> Result<Option<Kept>, ChannelError>;

    /// `event` sent to the conversation `reference` refers to.
    fn sent_to<'a>(
        provider: &'a Self::Provider,
        reference: &'a Metadata,
        event: &'a RoomEvent,
    ) -> Called<'a, ProviderResult>;

    /// A personal conversation started, with its reference.
    fn personal_created<'a>(
        provider: &'a Self::Provider,
        service_url: &'a str,
        user_id: &'a str,
        tenant_id: Option<String>,
    ) -> Called<'a, Result<Kept, ChannelError>>;

    /// A channel's conversation started, with its reference.
    fn channel_created<'a>(
        provider: &'a Self::Provider,
        service_url: &'a str,
        channel_id: &'a str,
        tenant_id: Option<String>,
    ) -> Called<'a, Result<Kept, ChannelError>>;

    /// The member `member_id` of the conversation `activity` came from, as
    /// JSON, or none.
    fn member<'a>(
        provider: &'a Self::Provider,
        activity: &'a Metadata,
        member_id: &'a str,
    ) -> Called<'a, Result<Option<Value>, ChannelError>>;

    /// The members of the conversation `activity` came from, `max_count` at
    /// most, as a JSON list.
    fn members<'a>(
        provider: &'a Self::Provider,
        activity: &'a Metadata,
        max_count: Option<usize>,
    ) -> Called<'a, Result<Value, ChannelError>>;

    /// Python's `parse_teams_webhook(payload, channel_id)`.
    ///
    /// # Errors
    ///
    /// What the vendor's reader refuses.
    fn webhook(
        payload: &Metadata,
        channel_id: &ChannelId,
    ) -> Result<Vec<InboundMessage>, ChannelError>;

    /// Python's `parse_teams_activity(payload)`.
    ///
    /// # Errors
    ///
    /// What the vendor's reader refuses.
    fn activity(payload: &Metadata) -> Result<Metadata, ChannelError>;

    /// Python's `is_bot_added(payload, bot_id)`.
    ///
    /// # Errors
    ///
    /// What the vendor's reader refuses.
    fn bot_added(payload: &Metadata, bot_id: Option<&str>) -> Result<bool, ChannelError>;

    /// Python's `parse_teams_reactions(payload)`.
    ///
    /// # Errors
    ///
    /// What the vendor's reader refuses.
    fn reactions(payload: &Metadata) -> Result<Vec<Metadata>, ChannelError>;
}

/// Builds a provider of a vendor from a configuration's JSON form and its
/// secrets, for a replay pointed at a fake at a clock.
type Builds =
    fn(Python<'_>, &str, &Keys, Option<(SocketAddr, f64)>) -> PyResult<PythonTeamsProvider>;

/// The entries of one Teams vendor, by its name.
pub(crate) struct TeamsEntries {
    name: &'static str,
    label: &'static str,
    provider: Builds,
    form: fn(Python<'_>, &str) -> PyResult<String>,
    webhook: fn(&Metadata, &ChannelId) -> Result<Vec<InboundMessage>, ChannelError>,
    activity: fn(&Metadata) -> Result<Metadata, ChannelError>,
    bot_added: fn(&Metadata, Option<&str>) -> Result<bool, ChannelError>,
    reactions: fn(&Metadata) -> Result<Vec<Metadata>, ChannelError>,
    reference_of: fn(&Metadata) -> Result<Option<Kept>, ChannelError>,
}

impl TeamsEntries {
    /// The entries of the Teams vendor `V`.
    pub(crate) const fn of<V: TeamsVendor>() -> Self {
        Self {
            name: V::NAME,
            label: V::LABEL,
            provider: provider_of::<V>,
            form: form_of::<V>,
            webhook: V::webhook,
            activity: V::activity,
            bot_added: V::bot_added,
            reactions: V::reactions,
            reference_of: V::reference_of,
        }
    }
}

/// The provider `config_json` configures, with the secrets `keys`; a
/// replay's where `replay` names its fake and its clock.
fn provider_of<V: TeamsVendor>(
    py: Python<'_>,
    config_json: &str,
    keys: &Keys,
    replay: Option<(SocketAddr, f64)>,
) -> PyResult<PythonTeamsProvider> {
    let config: V::Config = read_value(config_json)?;
    let built = V::built(V::keyed(config, keys));
    let held = match replay {
        Some((fake, clock)) => built
            .and_then(|provider| V::replaying(provider, fake, clock))
            .map(|(provider, waits)| PythonTeamsProvider::holding::<V>(provider, Some(waits))),
        None => built.map(|provider| PythonTeamsProvider::holding::<V>(provider, None)),
    };
    let held = held.map_err(|error| Failure::from(error).raised(py))?;
    if held.name() == V::RECORDED_AS {
        Ok(held)
    } else {
        Err(Failure::misnamed(V::LABEL).raised(py))
    }
}

/// The configuration `json` writes, read from a value rather than from the
/// text: its validator's words, with no line or column of the text after
/// them, as Python's `ValueError`.
fn read_value<C: DeserializeOwned>(json: &str) -> PyResult<C> {
    let value: Value =
        serde_json::from_str(json).map_err(|error| PyValueError::new_err(error.to_string()))?;
    serde_json::from_value(value).map_err(|error| PyValueError::new_err(error.to_string()))
}

/// The configuration `config_json` writes, read and written back: the
/// secrets written masked.
fn form_of<V: TeamsVendor>(py: Python<'_>, config_json: &str) -> PyResult<String> {
    let config: V::Config = read_value(config_json)?;
    written(&config, "the configuration").map_err(|failure| failure.raised(py))
}

/// The entries of the Teams vendor named `vendor`.
fn entries(vendor: &str) -> PyResult<&'static TeamsEntries> {
    let mut held = vendors::TEAMS_VENDORS.iter();
    held.find(|entries| entries.name == vendor).ok_or_else(|| {
        PyValueError::new_err("the native module holds no Teams provider of that name")
    })
}

/// The Teams provider of `vendor` that the configuration `config_json`
/// writes configures, with the secrets `secrets` maps by member: the
/// secrets cross apart, never inside the JSON text.
#[pyfunction]
fn teams_provider(
    py: Python<'_>,
    vendor: &str,
    config_json: &str,
    secrets: &Bound<'_, PyDict>,
) -> PyResult<PythonTeamsProvider> {
    let entries = entries(vendor)?;
    guarded(py, entries.label, || {
        (entries.provider)(py, config_json, &keys_of(secrets)?, None)
    })
}

/// For the replay of the recorded cases, never for a host: the provider
/// [`teams_provider`] builds, Microsoft's endpoints served at `host:port`,
/// a loopback address, over plain HTTP, its clock at `clock`.
#[pyfunction]
fn _teams_replaying(
    py: Python<'_>,
    vendor: &str,
    config_json: &str,
    secrets: &Bound<'_, PyDict>,
    host: &str,
    port: u16,
    clock: f64,
) -> PyResult<PythonTeamsProvider> {
    let entries = entries(vendor)?;
    let host: IpAddr = host
        .parse()
        .map_err(|_| PyValueError::new_err("a replay's fake is named by its IP address"))?;
    guarded(py, entries.label, || {
        let replay = Some((SocketAddr::new(host, port), clock));
        (entries.provider)(py, config_json, &keys_of(secrets)?, replay)
    })
}

/// The JSON form of the configuration `config_json` writes for the Teams
/// vendor `vendor`: what refuses it raises `ValueError` in the vendor's
/// validator's words.
#[pyfunction]
fn teams_config_form(py: Python<'_>, vendor: &str, config_json: &str) -> PyResult<String> {
    let entries = entries(vendor)?;
    guarded(py, entries.label, || (entries.form)(py, config_json))
}

/// What one of the vendor's readers makes of `payload_json`, as JSON.
fn read_by<T: Serialize>(
    py: Python<'_>,
    vendor: &str,
    payload_json: &str,
    reader: impl FnOnce(&TeamsEntries, &Metadata) -> Result<T, ChannelError>,
) -> PyResult<String> {
    let entries = entries(vendor)?;
    guarded(py, entries.label, || {
        let payload = object(payload_json, "payload")?;
        let read = reader(entries, &payload).map_err(|error| raised(py, error, entries.label))?;
        written(&read, "what was read").map_err(|failure| failure.raised(py))
    })
}

/// The messages the activity `payload_json` brings on `channel_id`: the
/// list's JSON form.
#[pyfunction]
fn teams_webhook(
    py: Python<'_>,
    vendor: &str,
    payload_json: &str,
    channel_id: &str,
) -> PyResult<String> {
    let channel = channel(channel_id)?;
    read_by(py, vendor, payload_json, |entries, payload| {
        (entries.webhook)(payload, &channel)
    })
}

/// What the vendor's `parse_teams_activity` reads of `payload_json`.
#[pyfunction]
fn teams_activity(py: Python<'_>, vendor: &str, payload_json: &str) -> PyResult<String> {
    read_by(py, vendor, payload_json, |entries, payload| {
        (entries.activity)(payload)
    })
}

/// Whether the activity `payload_json` adds the bot `bot_id`.
#[pyfunction]
#[pyo3(signature = (vendor, payload_json, bot_id = None))]
fn teams_bot_added(
    py: Python<'_>,
    vendor: &str,
    payload_json: &str,
    bot_id: Option<&str>,
) -> PyResult<bool> {
    let entries = entries(vendor)?;
    guarded(py, entries.label, || {
        let payload = object(payload_json, "payload")?;
        (entries.bot_added)(&payload, bot_id).map_err(|error| raised(py, error, entries.label))
    })
}

/// The reactions of the activity `payload_json`, as JSON.
#[pyfunction]
fn teams_reactions(py: Python<'_>, vendor: &str, payload_json: &str) -> PyResult<String> {
    read_by(py, vendor, payload_json, |entries, payload| {
        (entries.reactions)(payload)
    })
}

/// The conversation the activity `activity_json` is in and the reference
/// the store keeps of it, as JSON; None for an activity whose conversation
/// names no id. What Python raises of an activity its SDK cannot read is
/// raised.
#[pyfunction]
fn teams_reference_of(
    py: Python<'_>,
    vendor: &str,
    activity_json: &str,
) -> PyResult<Option<(String, String)>> {
    let entries = entries(vendor)?;
    guarded(py, entries.label, || {
        let activity = object(activity_json, "activity")?;
        let kept = (entries.reference_of)(&activity).map_err(|error| exception_of(py, error))?;
        kept.map(|(id, reference)| {
            let reference = written(&reference, "the reference");
            Ok((id, reference.map_err(|failure| failure.raised(py))?))
        })
        .transpose()
    })
}

/// The names of the Teams vendors the module holds, in no order.
#[pyfunction]
fn teams_vendors() -> Vec<&'static str> {
    vendors::TEAMS_VENDORS
        .iter()
        .map(|entries| entries.name)
        .collect()
}

/// Adds the entries every Teams vendor gets to the native module.
pub(crate) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(teams_provider, module)?)?;
    module.add_function(wrap_pyfunction!(_teams_replaying, module)?)?;
    module.add_function(wrap_pyfunction!(teams_config_form, module)?)?;
    module.add_function(wrap_pyfunction!(teams_webhook, module)?)?;
    module.add_function(wrap_pyfunction!(teams_activity, module)?)?;
    module.add_function(wrap_pyfunction!(teams_bot_added, module)?)?;
    module.add_function(wrap_pyfunction!(teams_reactions, module)?)?;
    module.add_function(wrap_pyfunction!(teams_reference_of, module)?)?;
    module.add_function(wrap_pyfunction!(teams_vendors, module)?)?;
    module.add_class::<PythonTeamsProvider>()
}

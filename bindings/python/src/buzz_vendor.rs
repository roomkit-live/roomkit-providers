//! What a Buzz vendor gives the native module, and the entries every Buzz
//! vendor gets for it: as `discord_vendor` does for the Discord ones, whose
//! readers of a configuration it shares.
//!
//! A Buzz vendor's module of `vendors` states its configuration, how its
//! relay source and the provider over it are built from it, how the source
//! is driven, how an event is read, and the names `RoomKit` knows it by
//! ([`BuzzVendor`]). Every entry Python calls is written here once: the
//! source built from the JSON form of its configuration, its secrets
//! crossing apart and opened here, the source a replay drives, and the
//! readers of an event by the vendor's name.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use futures_core::Stream;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::PyDict;
use roomkit::ChannelError;
use roomkit::providers::buzz::BuzzRelayProvider;
use roomkit_ai::ProviderError;
use roomkit_core::model::{ChannelId, ProviderResult, RoomEvent};
use roomkit_providers_buzz::{BuzzReplay, BuzzTurns};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::buzz::{_buzz_replaying, PythonBuzzProvider, PythonBuzzRelay, PythonBuzzReplay};
use super::buzz::{PythonBuzzTurns, Setup};
use super::errors::guarded;
use super::provider::written;
use super::sms::raised;
use super::sms_vendor::{Keys, channel, keys_of, read};
use super::vendors;

/// A source's events, each in the JSON form the package reads: `{"kind":
/// "message", "message": ...}` for a message read, `{"kind": "unparsed",
/// "event": ..., "own_pubkey": ...}` for an event handed to the host's own
/// parser, `{"kind": "reaction", "reaction": ...}` for a reaction,
/// `{"kind": "owner_command", "command": ..., "event": ...}` for an owner's
/// command, and `{"kind": "status", "status": ..., "error": ...}` for each
/// status the source sets.
pub(crate) type Events = Pin<Box<dyn Stream<Item = Value> + Send>>;

/// A future of a vendor's source or provider.
pub(crate) type Waiting<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// What a send gave: its result, and the warning `RoomKit`'s provider logs
/// of it, if any, which the package logs.
pub(crate) type Warned = (ProviderResult, Option<String>);

/// What a reader of the relay's events is asked: Python's function, and
/// its arguments beside the event.
#[derive(Debug)]
pub(crate) enum Reading<'a> {
    /// `parse_buzz_event(event, channel_id, *, own_pubkey, ignore_own)`.
    Event {
        channel_id: &'a ChannelId,
        own_pubkey: Option<&'a str>,
        ignore_own: bool,
    },
    /// `parse_buzz_reaction(event)`.
    Reaction,
    /// `huddle_announcement_parser(channel_id, *, started_after)(event,
    /// own_pubkey)`.
    Huddle {
        channel_id: &'a ChannelId,
        own_pubkey: Option<&'a str>,
        started_after: Option<i64>,
    },
}

/// A Buzz vendor's own part: what its module of `vendors` writes.
pub(crate) trait BuzzVendor: 'static {
    /// The configuration, read and written in the JSON form of its Python
    /// model.
    type Config: DeserializeOwned + Serialize;

    /// The relay source: Python's source.
    type Relay: Send + Sync + 'static;

    /// The provider over the source.
    type Provider: BuzzRelayProvider;

    /// The name the package asks for the vendor by, among Buzz vendors.
    const NAME: &'static str;

    /// What the failures carry as their provider.
    const LABEL: &'static str;

    /// `config` with its secrets, `keys`.
    fn keyed(config: Self::Config, keys: &Keys) -> Self::Config;

    /// The source `config` configures, built as `setup` says.
    ///
    /// # Errors
    ///
    /// A configuration the source refuses, in Python's words.
    fn relay(config: Self::Config, setup: Setup) -> Result<Self::Relay, ProviderError>;

    /// The provider over `relay`.
    fn provider(relay: &Self::Relay) -> Self::Provider;

    /// A source built as `relay` was, as a replay of recorded cases drives
    /// it: its clock and waits `script`'s, its bridge's requests each
    /// answered within `read`.
    ///
    /// # Errors
    ///
    /// A source that cannot be built again.
    fn replaying(
        relay: &Self::Relay,
        script: &BuzzReplay,
        read: Duration,
    ) -> Result<Self::Relay, ProviderError>;

    /// The source's name.
    fn name(relay: &Self::Relay) -> String;

    /// The agent's public key, in hex.
    fn pubkey(relay: &Self::Relay) -> String;

    /// Where `relay` stands: `stopped`, `connecting`, `connected`,
    /// `reconnecting` or `error`.
    fn status(relay: &Self::Relay) -> &'static str;

    /// Why `relay` stands in error, where it does.
    fn error(relay: &Self::Relay) -> Option<String>;

    /// Hands the owner's commands on from now on, or no more.
    fn owner_commands(relay: &Self::Relay, handed: bool);

    /// Connects `relay`: its events from then on, and what the host says of
    /// each it handled. Called on the bridge's runtime, which the
    /// connection runs on.
    ///
    /// # Errors
    ///
    /// A source started already.
    fn start(relay: &Self::Relay) -> Result<(Events, BuzzTurns), ProviderError>;

    /// Stops `relay`, its goodbye said: begun at the call, it runs to its
    /// end whether what it gives is awaited or not.
    fn stop(relay: &Self::Relay) -> Waiting<'static, ()>;

    /// Closes `relay`'s connection without its goodbye: what Python's
    /// cancelled start does. Begun at the call, as `stop`.
    fn close(relay: &Self::Relay) -> Waiting<'static, ()>;

    /// Closes `relay`'s connection now: the end a stop began skips the
    /// rest of its goodbye. What Python's cut stop does. Begun at the call,
    /// as `stop`.
    fn close_now(relay: &Self::Relay) -> Waiting<'static, ()>;

    /// Returns once `relay` handled `count` events since it was built: a
    /// replay's.
    fn until_handled(relay: &Self::Relay, count: usize) -> Waiting<'_, ()>;

    /// How many statuses `relay` handed on since it was built: a replay's.
    fn statuses_handed(relay: &Self::Relay) -> usize;

    /// `provider`'s call `call`, with the warning `RoomKit`'s provider logs
    /// of it.
    fn sent<'a>(
        provider: &'a Self::Provider,
        call: Call<'a>,
    ) -> Waiting<'a, Result<Warned, ChannelError>>;

    /// What the reader `reading` asks gives of `event`, in the JSON form
    /// Python's gives it: a message, a reaction's dict, or `null`.
    ///
    /// # Errors
    ///
    /// What the reader raises of the event.
    fn read(event: &Value, reading: &Reading<'_>) -> Result<Value, ChannelError>;
}

/// A call of the provider.
#[derive(Debug)]
pub(crate) enum Call<'a> {
    /// `send(event, to)`.
    Send(&'a RoomEvent, &'a str),
    /// `send_reaction(target_event_id, emoji)`.
    SendReaction(&'a str, &'a str),
    /// `remove_reaction(reaction_event_id)`.
    RemoveReaction(&'a str),
}

/// The reader of an event, as [`BuzzVendor::read`].
type Reader = fn(&Value, &Reading<'_>) -> Result<Value, ChannelError>;

/// The entries of one Buzz vendor, as the module looks them up by name.
#[derive(Debug)]
pub(crate) struct BuzzEntries {
    name: &'static str,
    label: &'static str,
    relay: fn(&str, &Keys, Setup) -> PyResult<PythonBuzzRelay>,
    form: fn(Python<'_>, &str) -> PyResult<String>,
    read: Reader,
}

impl BuzzEntries {
    /// The entries of the Buzz vendor `V`.
    pub(crate) const fn of<V: BuzzVendor>() -> Self {
        Self {
            name: V::NAME,
            label: V::LABEL,
            relay: relay_of::<V>,
            form: form_of::<V>,
            read: V::read,
        }
    }
}

/// The source `config_json` configures, with the secrets `keys`, built as
/// `setup` says, as Python holds it.
fn relay_of<V: BuzzVendor>(
    config_json: &str,
    keys: &Keys,
    setup: Setup,
) -> PyResult<PythonBuzzRelay> {
    let config: V::Config = read(config_json)?;
    let relay = V::relay(V::keyed(config, keys), setup);
    let relay = relay.map_err(|error| PyValueError::new_err(error.message))?;
    Ok(PythonBuzzRelay::holding::<V>(relay))
}

/// The configuration `config_json` writes, read and written back: the
/// secrets written masked.
fn form_of<V: BuzzVendor>(py: Python<'_>, config_json: &str) -> PyResult<String> {
    let config: V::Config = read(config_json)?;
    written(&config, "the configuration").map_err(|failure| failure.raised(py))
}

/// The entries of the Buzz vendor named `vendor`.
fn entries(vendor: &str) -> PyResult<&'static BuzzEntries> {
    let mut held = vendors::BUZZ_VENDORS.iter();
    held.find(|entries| entries.name == vendor).ok_or_else(|| {
        PyValueError::new_err("the native module holds no Buzz provider of that name")
    })
}

/// The relay source of `vendor` that the configuration `config_json`
/// writes configures, with the secrets `secrets` maps by member: its
/// messages arrive on `channel_id`, read from the relay channel
/// `relay_channel_id`, of `kinds` where named; each reaction handed on
/// where `reactions`; each event the parser would read handed unparsed
/// where `own_parser`. The secrets cross apart, never inside the JSON text.
/// A configuration the source refuses raises `ValueError`, in Python's
/// words.
#[pyfunction]
#[pyo3(signature = (vendor, config_json, secrets, channel_id, relay_channel_id, kinds, reactions, own_parser))]
#[expect(
    clippy::too_many_arguments,
    reason = "Python's source takes each of them, and they cross as they are given"
)]
fn buzz_relay(
    py: Python<'_>,
    vendor: &str,
    config_json: &str,
    secrets: &Bound<'_, PyDict>,
    channel_id: &str,
    relay_channel_id: String,
    kinds: Option<Vec<i64>>,
    reactions: bool,
    own_parser: bool,
) -> PyResult<PythonBuzzRelay> {
    let entries = entries(vendor)?;
    guarded(py, entries.label, || {
        let keys = keys_of(secrets)?;
        let kinds = kinds.map(kinds_of).transpose()?;
        let setup = Setup {
            channel_id: channel(channel_id)?,
            relay_channel_id,
            kinds,
            reactions,
            own_parser,
        };
        (entries.relay)(config_json, &keys, setup)
    })
}

/// `kinds` as Nostr writes a kind: an integer from 0 to 65535.
fn kinds_of(kinds: Vec<i64>) -> PyResult<Vec<u16>> {
    let kinds = kinds.into_iter().map(u16::try_from);
    kinds
        .collect::<Result<_, _>>()
        .map_err(|_| PyValueError::new_err("a Nostr kind is an integer from 0 to 65535"))
}

/// The JSON form of the configuration `config_json` writes for the Buzz
/// vendor `vendor`, as [`form_of`] makes it.
#[pyfunction]
fn buzz_config_form(py: Python<'_>, vendor: &str, config_json: &str) -> PyResult<String> {
    let entries = entries(vendor)?;
    guarded(py, entries.label, || (entries.form)(py, config_json))
}

/// What the reader `reader` of Python's gives of the event `event_json`
/// writes: `parse_buzz_event`, `parse_buzz_reaction` or
/// `huddle_announcement_parser`, with the arguments it takes beside the
/// event. Its JSON form: a message, a reaction's dict, or `null`.
#[pyfunction]
#[pyo3(signature = (vendor, reader, event_json, *, channel_id = None, own_pubkey = None, ignore_own = true, started_after = None))]
#[expect(
    clippy::too_many_arguments,
    reason = "Python's readers take each of them, and they cross as they are given"
)]
fn buzz_read(
    py: Python<'_>,
    vendor: &str,
    reader: &str,
    event_json: &str,
    channel_id: Option<&str>,
    own_pubkey: Option<&str>,
    ignore_own: bool,
    started_after: Option<i64>,
) -> PyResult<String> {
    let entries = entries(vendor)?;
    guarded(py, entries.label, || {
        let event: Value = read(event_json)?;
        let channel_id = channel_id.map(channel).transpose()?;
        let channel_named = || {
            channel_id
                .as_ref()
                .ok_or_else(|| PyValueError::new_err("the reader reads into a channel"))
        };
        let reading = match reader {
            "parse_buzz_event" => Reading::Event {
                channel_id: channel_named()?,
                own_pubkey,
                ignore_own,
            },
            "parse_buzz_reaction" => Reading::Reaction,
            "huddle_announcement_parser" => Reading::Huddle {
                channel_id: channel_named()?,
                own_pubkey,
                started_after,
            },
            _ => {
                return Err(PyValueError::new_err(
                    "the native module holds no such reader",
                ));
            }
        };
        let given = (entries.read)(&event, &reading);
        let given = given.map_err(|error| raised(py, error, entries.label))?;
        written(&given, "what the reader gave").map_err(|failure| failure.raised(py))
    })
}

/// The names of the Buzz vendors the module holds, in no order.
#[pyfunction]
fn buzz_vendors() -> Vec<&'static str> {
    vendors::BUZZ_VENDORS
        .iter()
        .map(|entries| entries.name)
        .collect()
}

/// Adds the entries every Buzz vendor gets to the native module.
pub(crate) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(buzz_relay, module)?)?;
    module.add_function(wrap_pyfunction!(_buzz_replaying, module)?)?;
    module.add_function(wrap_pyfunction!(buzz_config_form, module)?)?;
    module.add_function(wrap_pyfunction!(buzz_read, module)?)?;
    module.add_function(wrap_pyfunction!(buzz_vendors, module)?)?;
    module.add_class::<PythonBuzzRelay>()?;
    module.add_class::<PythonBuzzProvider>()?;
    module.add_class::<PythonBuzzReplay>()?;
    module.add_class::<PythonBuzzTurns>()
}

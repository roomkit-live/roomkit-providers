//! What a Discord vendor gives the native module, and the entries every
//! Discord vendor gets for it: as `telegram_vendor` does for the Telegram
//! ones, whose readers of a configuration it shares.
//!
//! A Discord vendor's module of `vendors` states its configuration, how its
//! gateway and the bot beside it are built from it, how the gateway is
//! driven, how a message is read, and the names `RoomKit` knows it by
//! ([`DiscordVendor`]). Every entry Python calls is written here once: the
//! gateway built from the JSON form of its configuration, its secrets
//! crossing apart and opened here, the gateway and the bot a replay drives,
//! and the reader of a message by the vendor's name.

use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::time::Duration;

use futures_core::Stream;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::PyDict;
use roomkit::ChannelError;
use roomkit::providers::discord::DiscordProvider;
use roomkit_ai::ProviderError;
use roomkit_core::model::{ChannelId, InboundMessage};
use roomkit_providers_client::ReplayWaits;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::discord::{PythonDiscordBot, PythonDiscordGateway};
use super::errors::{Failure, guarded};
use super::provider::written;
use super::sms::raised;
use super::sms_vendor::{Keys, channel, keys_of, read};
use super::vendor::PythonReplayWaits;
use super::vendors;

/// A gateway's events, each in the JSON form the package reads: `{"kind":
/// "message", "message": ...}` for a message read, `{"kind": "reaction",
/// "reaction": ...}` for a reaction, `{"kind": "unparsed", "message": ...,
/// "bot_user_id": ...}` for a message handed to the host's own parser.
pub(crate) type Events = Pin<Box<dyn Stream<Item = Value> + Send>>;

/// A future of a vendor's gateway.
pub(crate) type Waiting<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A Discord vendor's own part: what its module of `vendors` writes.
pub(crate) trait DiscordVendor: 'static {
    /// The configuration, read and written in the JSON form of its Python
    /// model.
    type Config: DeserializeOwned + Serialize;

    /// The gateway: Python's source.
    type Gateway: Send + Sync + 'static;

    /// The bot that sends beside the gateway: the provider.
    type Provider: DiscordProvider;

    /// The name the package asks for the vendor by, among Discord vendors.
    const NAME: &'static str;

    /// The name `RoomKit` records the bot under, which its
    /// [`name`](DiscordProvider::name) must answer.
    const RECORDED_AS: &'static str;

    /// What the failures carry as their provider.
    const LABEL: &'static str;

    /// `config` with its secrets, `keys`.
    fn keyed(config: Self::Config, keys: &Keys) -> Self::Config;

    /// The gateway `config` configures, whose messages arrive on the
    /// channel `channel_id`, each handed unparsed where `own_parser`.
    fn gateway(config: Self::Config, channel_id: ChannelId, own_parser: bool) -> Self::Gateway;

    /// The bot beside `gateway`.
    ///
    /// # Errors
    ///
    /// A bot that cannot be built.
    fn bot(gateway: &Self::Gateway) -> Result<Self::Provider, ProviderError>;

    /// `gateway` and the bot beside it, as a replay of recorded cases
    /// drives them: the gateway connecting to `gateway_url`, a loopback
    /// WebSocket fake; the bot's requests sent to `fake`, a loopback
    /// address, each answered within `read`; its clock at `clock`; its
    /// waits kept, which it gives back.
    ///
    /// # Errors
    ///
    /// A fake that is no loopback address.
    fn replaying(
        gateway: Self::Gateway,
        gateway_url: &str,
        fake: SocketAddr,
        clock: f64,
        read: Duration,
    ) -> Result<(Self::Gateway, Self::Provider, ReplayWaits), ProviderError>;

    /// The source's name.
    fn name(gateway: &Self::Gateway) -> String;

    /// Where `gateway` stands: `stopped`, `connecting`, `connected` or
    /// `error`.
    fn status(gateway: &Self::Gateway) -> &'static str;

    /// Why `gateway` stands in error, where it does.
    fn error(gateway: &Self::Gateway) -> Option<String>;

    /// Connects `gateway`: its events from then on. Called on the bridge's
    /// runtime, which the connection runs on.
    ///
    /// # Errors
    ///
    /// A gateway started already.
    fn start(gateway: &Self::Gateway) -> Result<Events, ProviderError>;

    /// Closes `gateway`'s connection.
    fn stop(gateway: &Self::Gateway) -> Waiting<'_, ()>;

    /// Whether `gateway` got connected, once it stands otherwise than
    /// connecting.
    fn connected(gateway: &Self::Gateway) -> Waiting<'_, bool>;

    /// Python's `parse_discord_message(message, channel_id, *, bot_user_id,
    /// ignore_bots)`, `message` the JSON form of the attributes it reads.
    ///
    /// # Errors
    ///
    /// A message that does not read.
    fn read(
        message: &Value,
        channel_id: &ChannelId,
        bot_user_id: Option<&str>,
        ignore_bots: bool,
    ) -> Result<Option<InboundMessage>, ChannelError>;
}

/// What a replay drives: the gateway, the bot beside it, and the bot's
/// waits.
type Replayed = (PythonDiscordGateway, PythonDiscordBot, PythonReplayWaits);

/// Where a replay sends: the fake gateway's URL, the fake REST API's
/// address, the clock, and how long a request is answered within.
struct Fakes<'a> {
    gateway_url: &'a str,
    fake: SocketAddr,
    clock: f64,
    read: Duration,
}

/// The reader of a message, as [`DiscordVendor::read`].
type Reader =
    fn(&Value, &ChannelId, Option<&str>, bool) -> Result<Option<InboundMessage>, ChannelError>;

/// The entries of one Discord vendor, as the module looks them up by name.
#[derive(Debug)]
pub(crate) struct DiscordEntries {
    name: &'static str,
    label: &'static str,
    gateway: fn(Python<'_>, &str, &Keys, &str, bool) -> PyResult<PythonDiscordGateway>,
    replaying: fn(Python<'_>, &str, &Keys, &str, bool, &Fakes<'_>) -> PyResult<Replayed>,
    form: fn(Python<'_>, &str) -> PyResult<String>,
    read: Reader,
}

impl DiscordEntries {
    /// The entries of the Discord vendor `V`.
    pub(crate) const fn of<V: DiscordVendor>() -> Self {
        Self {
            name: V::NAME,
            label: V::LABEL,
            gateway: gateway_of::<V>,
            replaying: replaying_of::<V>,
            form: form_of::<V>,
            read: V::read,
        }
    }
}

/// The gateway `config_json` configures, with the secrets `keys`, whose
/// messages arrive on `channel_id`, each handed unparsed where
/// `own_parser`.
fn built<V: DiscordVendor>(
    config_json: &str,
    keys: &Keys,
    channel_id: &str,
    own_parser: bool,
) -> PyResult<V::Gateway> {
    let config: V::Config = read(config_json)?;
    Ok(V::gateway(
        V::keyed(config, keys),
        channel(channel_id)?,
        own_parser,
    ))
}

/// The gateway [`built`] builds, as Python holds it.
fn gateway_of<V: DiscordVendor>(
    _py: Python<'_>,
    config_json: &str,
    keys: &Keys,
    channel_id: &str,
    own_parser: bool,
) -> PyResult<PythonDiscordGateway> {
    let gateway = built::<V>(config_json, keys, channel_id, own_parser)?;
    Ok(PythonDiscordGateway::holding::<V>(gateway))
}

/// The gateway [`built`] builds and the bot beside it, as a replay drives
/// them at `fakes`.
fn replaying_of<V: DiscordVendor>(
    py: Python<'_>,
    config_json: &str,
    keys: &Keys,
    channel_id: &str,
    own_parser: bool,
    fakes: &Fakes<'_>,
) -> PyResult<Replayed> {
    let gateway = built::<V>(config_json, keys, channel_id, own_parser)?;
    let replayed = V::replaying(
        gateway,
        fakes.gateway_url,
        fakes.fake,
        fakes.clock,
        fakes.read,
    );
    let (gateway, bot, waits) = replayed.map_err(|error| Failure::from(error).raised(py))?;
    if bot.name() != V::RECORDED_AS {
        return Err(Failure::misnamed(V::LABEL).raised(py));
    }
    Ok((
        PythonDiscordGateway::holding::<V>(gateway),
        PythonDiscordBot::of::<V>(bot),
        PythonReplayWaits::of(waits),
    ))
}

/// The configuration `config_json` writes, read and written back: the
/// secrets written masked.
fn form_of<V: DiscordVendor>(py: Python<'_>, config_json: &str) -> PyResult<String> {
    let config: V::Config = read(config_json)?;
    written(&config, "the configuration").map_err(|failure| failure.raised(py))
}

/// The entries of the Discord vendor named `vendor`.
fn entries(vendor: &str) -> PyResult<&'static DiscordEntries> {
    let mut held = vendors::DISCORD_VENDORS.iter();
    held.find(|entries| entries.name == vendor).ok_or_else(|| {
        PyValueError::new_err("the native module holds no Discord provider of that name")
    })
}

/// The Discord gateway of `vendor` that the configuration `config_json`
/// writes configures, with the secrets `secrets` maps by member, whose
/// messages arrive on `channel_id`, each handed unparsed where
/// `own_parser`: the secrets cross apart, never inside the JSON text.
#[pyfunction]
fn discord_gateway(
    py: Python<'_>,
    vendor: &str,
    config_json: &str,
    secrets: &Bound<'_, PyDict>,
    channel_id: &str,
    own_parser: bool,
) -> PyResult<PythonDiscordGateway> {
    let entries = entries(vendor)?;
    guarded(py, entries.label, || {
        let keys = keys_of(secrets)?;
        (entries.gateway)(py, config_json, &keys, channel_id, own_parser)
    })
}

/// For the replay of the recorded cases, never for a host: the gateway
/// [`discord_gateway`] builds, connecting to `gateway_url`, a loopback
/// WebSocket fake, and the bot beside it, sending to `host:port`, a
/// loopback address, over plain HTTP, each request answered within
/// `read_timeout` seconds, its clock at `clock`; with the bot's waits.
#[pyfunction]
#[expect(
    clippy::too_many_arguments,
    reason = "a private entry of the replay, whose arguments are the fakes"
)]
fn _discord_replaying(
    py: Python<'_>,
    vendor: &str,
    config_json: &str,
    secrets: &Bound<'_, PyDict>,
    channel_id: &str,
    own_parser: bool,
    gateway_url: &str,
    host: &str,
    port: u16,
    clock: f64,
    read_timeout: f64,
) -> PyResult<Replayed> {
    let entries = entries(vendor)?;
    let host: IpAddr = host
        .parse()
        .map_err(|_| PyValueError::new_err("a replay's fake is named by its IP address"))?;
    let read = Duration::try_from_secs_f64(read_timeout)
        .map_err(|_| PyValueError::new_err("a replay's timeout is a duration"))?;
    guarded(py, entries.label, || {
        let fakes = Fakes {
            gateway_url,
            fake: SocketAddr::new(host, port),
            clock,
            read,
        };
        let keys = keys_of(secrets)?;
        (entries.replaying)(py, config_json, &keys, channel_id, own_parser, &fakes)
    })
}

/// The JSON form of the configuration `config_json` writes for the Discord
/// vendor `vendor`, as [`form_of`] makes it.
#[pyfunction]
fn discord_config_form(py: Python<'_>, vendor: &str, config_json: &str) -> PyResult<String> {
    let entries = entries(vendor)?;
    guarded(py, entries.label, || (entries.form)(py, config_json))
}

/// The message Python's `parse_discord_message` reads of the attributes
/// `message_json` writes, received on `channel_id`: its JSON form, or
/// `null` for a message it leaves out.
#[pyfunction]
#[pyo3(signature = (vendor, message_json, channel_id, bot_user_id, ignore_bots))]
fn discord_read(
    py: Python<'_>,
    vendor: &str,
    message_json: &str,
    channel_id: &str,
    bot_user_id: Option<&str>,
    ignore_bots: bool,
) -> PyResult<String> {
    let entries = entries(vendor)?;
    guarded(py, entries.label, || {
        let message: Value = read(message_json)?;
        let channel_id = channel(channel_id)?;
        let parsed = (entries.read)(&message, &channel_id, bot_user_id, ignore_bots);
        let parsed = parsed.map_err(|error| raised(py, error, entries.label))?;
        written(&parsed, "the message").map_err(|failure| failure.raised(py))
    })
}

/// The names of the Discord vendors the module holds, in no order.
#[pyfunction]
fn discord_vendors() -> Vec<&'static str> {
    vendors::DISCORD_VENDORS
        .iter()
        .map(|entries| entries.name)
        .collect()
}

/// Adds the entries every Discord vendor gets to the native module.
pub(crate) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(discord_gateway, module)?)?;
    module.add_function(wrap_pyfunction!(_discord_replaying, module)?)?;
    module.add_function(wrap_pyfunction!(discord_config_form, module)?)?;
    module.add_function(wrap_pyfunction!(discord_read, module)?)?;
    module.add_function(wrap_pyfunction!(discord_vendors, module)?)?;
    module.add_class::<PythonDiscordGateway>()?;
    module.add_class::<PythonDiscordBot>()
}

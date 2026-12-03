//! A RoomKit Discord gateway and bot over any Discord vendor: one native
//! class holds the gateway, one the bot, whatever their vendor.
//!
//! The gateway is a source: started, it gives a stream of its events, each
//! as JSON, which Python reads as it reads a generation's stream (`stream`):
//! a bounded number of items read ahead between two crossings, the reading
//! stopped when the stream is closed. Its stop, and the wait until it is
//! connected, are awaitables; where it stands, and why it stands in error,
//! are read without waiting.
//!
//! A send of the bot crosses as a Telegram provider's does: the event as
//! JSON and the recipient go in; the result comes back as JSON, or as the
//! exception the send raised in its place, with how long each request it
//! measured took (`roomkit.delivery.send_ms`, read on a telemetry of the
//! call's own) and the provider the measure names, and the warning
//! `RoomKit`'s provider logs of a send Discord refused or that got no
//! answer, which Python logs.
//! A reaction crosses the same way, its result `null`, with no warning.

use std::future::Future;
use std::marker::PhantomData;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyTuple;
use roomkit::ChannelError;
use roomkit::providers::discord::DiscordProvider;
use roomkit::telemetry::{MockTelemetryProvider, TelemetryProvider, with_telemetry};
use roomkit_ai::ProviderError;
use roomkit_core::model::RoomEvent;
use roomkit_providers_client::items::{Yielder, items, next};
use tokio_util::sync::CancellationToken;

use super::discord_vendor::{DiscordVendor, Events, Warned};
use super::errors::{Failure, guarded};
use super::fork::{self, Kept};
use super::provider::written;
use super::runtime;
use super::sms::raised;
use super::stream::{Feed, PythonStream};
use super::vendor::PythonReplayWaits;

/// The measure a send writes of its request.
const SEND_MS: &str = "roomkit.delivery.send_ms";

/// The attribute of the measure that names the provider.
const PROVIDER: &str = "provider";

/// What a send or a reaction gave, as it crosses: the result as JSON or the
/// error raised in its place, each measure of a request the provider took,
/// in milliseconds, with the provider it names, in order, and the warning
/// `RoomKit`'s provider logs of it, if any.
struct Sent {
    given: Result<String, ChannelError>,
    send_ms: Vec<(f64, String)>,
    warning: Option<String>,
    label: String,
}

impl<'py> IntoPyObject<'py> for Sent {
    type Target = PyTuple;
    type Output = Bound<'py, PyTuple>;
    type Error = PyErr;

    /// `(result_json, send_ms, warning)`, the result being the exception
    /// itself where the call failed, Python's class where the error has
    /// one: Python raises it once the measures are written.
    fn into_pyobject(self, py: Python<'py>) -> Result<Self::Output, Self::Error> {
        let given = match self.given {
            Ok(json) => json.into_pyobject(py)?.into_any(),
            Err(error) => raised(py, error, &self.label)
                .into_value(py)
                .into_bound(py)
                .into_any(),
        };
        (given, self.send_ms, self.warning).into_pyobject(py)
    }
}

/// A boxed future of a held bot or gateway.
type Boxed<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A Discord bot as the class holds it, whatever its vendor.
trait HeldBot: Send + Sync {
    fn dyn_name(&self) -> &str;

    fn dyn_send<'a>(
        &'a self,
        event: &'a RoomEvent,
        to: &'a str,
    ) -> Boxed<'a, Result<Warned, ChannelError>>;

    fn dyn_send_reaction<'a>(
        &'a self,
        channel_id: &'a str,
        message_id: &'a str,
        emoji: &'a str,
    ) -> Boxed<'a, Result<(), ChannelError>>;

    fn dyn_close(&self) -> Boxed<'_, ()>;
}

/// The bot of the Discord vendor `V`, as the class holds it.
struct BotOf<V: DiscordVendor> {
    bot: V::Provider,
    vendor: PhantomData<fn() -> V>,
}

impl<V: DiscordVendor> HeldBot for BotOf<V> {
    fn dyn_name(&self) -> &str {
        self.bot.name()
    }

    fn dyn_send<'a>(
        &'a self,
        event: &'a RoomEvent,
        to: &'a str,
    ) -> Boxed<'a, Result<Warned, ChannelError>> {
        V::send(&self.bot, event, to)
    }

    fn dyn_send_reaction<'a>(
        &'a self,
        channel_id: &'a str,
        message_id: &'a str,
        emoji: &'a str,
    ) -> Boxed<'a, Result<(), ChannelError>> {
        Box::pin(self.bot.send_reaction(channel_id, message_id, emoji))
    }

    fn dyn_close(&self) -> Boxed<'_, ()> {
        Box::pin(self.bot.close())
    }
}

/// What a replay drives: the gateway, the bot beside it, and the bot's
/// waits.
type Replayed = (PythonDiscordGateway, PythonDiscordBot, PythonReplayWaits);

/// Where a replay sends: the fake gateway's URL and how long the gateway
/// waits there for one more guild, the fake REST API's address, the clock,
/// and how long a request is answered within.
struct Fakes<'a> {
    gateway_url: &'a str,
    guild_ready: Duration,
    fake: SocketAddr,
    clock: f64,
    read: Duration,
}

/// A Discord gateway as the class holds it, whatever its vendor.
trait HeldGateway: Send + Sync {
    fn dyn_name(&self) -> String;

    fn dyn_status(&self) -> &'static str;

    fn dyn_error(&self) -> Option<String>;

    fn dyn_start(&self) -> Result<Events, ProviderError>;

    fn dyn_stop(&self) -> Boxed<'_, ()>;

    fn dyn_connected(&self) -> Boxed<'_, bool>;

    fn dyn_bot(&self) -> Result<Arc<dyn HeldBot>, ProviderError>;

    fn dyn_replaying(&self, fakes: &Fakes<'_>) -> Result<Replayed, Failure>;
}

/// The gateway of the Discord vendor `V`, as the class holds it.
struct Holding<V: DiscordVendor> {
    gateway: V::Gateway,
    vendor: PhantomData<fn() -> V>,
}

impl<V: DiscordVendor> HeldGateway for Holding<V> {
    fn dyn_name(&self) -> String {
        V::name(&self.gateway)
    }

    fn dyn_status(&self) -> &'static str {
        V::status(&self.gateway)
    }

    fn dyn_error(&self) -> Option<String> {
        V::error(&self.gateway)
    }

    fn dyn_start(&self) -> Result<Events, ProviderError> {
        V::start(&self.gateway)
    }

    fn dyn_stop(&self) -> Boxed<'_, ()> {
        V::stop(&self.gateway)
    }

    fn dyn_connected(&self) -> Boxed<'_, bool> {
        V::connected(&self.gateway)
    }

    fn dyn_bot(&self) -> Result<Arc<dyn HeldBot>, ProviderError> {
        let bot = V::bot(&self.gateway)?;
        let held: Arc<dyn HeldBot> = Arc::new(BotOf::<V> {
            bot,
            vendor: PhantomData,
        });
        Ok(held)
    }

    fn dyn_replaying(&self, fakes: &Fakes<'_>) -> Result<Replayed, Failure> {
        let Fakes {
            gateway_url,
            guild_ready,
            fake,
            clock,
            read,
        } = *fakes;
        let (gateway, bot, waits) =
            V::replaying(&self.gateway, gateway_url, guild_ready, fake, clock, read)?;
        if bot.name() != V::RECORDED_AS {
            return Err(Failure::misnamed(V::LABEL));
        }
        Ok((
            PythonDiscordGateway::holding::<V>(gateway),
            PythonDiscordBot::of::<V>(bot),
            PythonReplayWaits::of(waits),
        ))
    }
}

/// A gateway's events as the stream Python reads crosses them: each as
/// JSON text.
fn feed_of(mut events: Events) -> Feed {
    Box::pin(items(
        move |out: Yielder<Result<String, Failure>>| async move {
            while let Some(event) = next(&mut events).await {
                out.give(written(&event, "the event")).await;
            }
        },
    ))
}

/// What a call on a gateway Python let go of is refused with.
const RELEASED: &str = "the gateway was released";

/// A Discord gateway, as Python holds it.
#[pyclass(name = "_DiscordGateway", frozen, module = "roomkit_providers._native")]
pub(crate) struct PythonDiscordGateway {
    gateway: Kept<Arc<dyn HeldGateway>>,
    /// Cancelled once Python let go of the gateway: the waits that hold it
    /// end, and the gateway with them.
    released: Kept<CancellationToken>,
    name: String,
    label: String,
}

impl Drop for PythonDiscordGateway {
    /// Ends the gateway's waits, but in a forked child, where cancelling
    /// could take a lock a thread of the parent held at the fork.
    fn drop(&mut self) {
        if !fork::is_forked()
            && let Some(released) = self.released.get()
        {
            released.cancel();
        }
    }
}

impl std::fmt::Debug for PythonDiscordGateway {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PythonDiscordGateway")
            .field("gateway", &self.name)
            .finish_non_exhaustive()
    }
}

impl PythonDiscordGateway {
    /// `gateway`, the Discord vendor `V`'s, as Python holds it.
    pub(crate) fn holding<V: DiscordVendor>(gateway: V::Gateway) -> Self {
        let gateway: Arc<dyn HeldGateway> = Arc::new(Holding::<V> {
            gateway,
            vendor: PhantomData,
        });
        Self {
            name: gateway.dyn_name(),
            label: V::LABEL.to_owned(),
            gateway: Kept::new(gateway),
            released: Kept::new(CancellationToken::new()),
        }
    }

    fn held(&self) -> PyResult<&Arc<dyn HeldGateway>> {
        let held = self.gateway.get();
        held.ok_or_else(|| PyRuntimeError::new_err(RELEASED))
    }
}

#[pymethods]
impl PythonDiscordGateway {
    /// The source's name: `discord:<channel_id>`.
    #[getter]
    fn name(&self) -> &str {
        &self.name
    }

    /// The label the gateway's failures carry.
    #[getter]
    fn label(&self) -> &str {
        &self.label
    }

    /// Where the gateway stands: `stopped`, `connecting`, `connected` or
    /// `error`. Refused in a forked child, which could find the gateway's
    /// state locked for good.
    #[getter]
    fn status(&self) -> PyResult<&'static str> {
        fork::ensure_unforked()?;
        Ok(self.held()?.dyn_status())
    }

    /// Why the gateway stands in error, or None. Refused in a forked child,
    /// as `status`.
    #[getter]
    fn error(&self) -> PyResult<Option<String>> {
        fork::ensure_unforked()?;
        Ok(self.held()?.dyn_error())
    }

    /// The bot that sends beside the gateway, while it is connected.
    fn bot(&self, py: Python<'_>) -> PyResult<PythonDiscordBot> {
        guarded(py, &self.label, || {
            fork::ensure_unforked()?;
            let bot = self.held()?.dyn_bot();
            let bot = bot.map_err(|error| Failure::from(error).raised(py))?;
            Ok(PythonDiscordBot::holding(bot, &self.label))
        })
    }

    /// Connects the gateway: an awaitable of the stream of its events, each
    /// as JSON, which ends once the gateway stops; or of the failure of a
    /// gateway started already.
    fn start<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let label = self.label.clone();
        guarded(py, &label, || {
            fork::ensure_unforked()?;
            let gateway = Arc::clone(self.held()?);
            let for_stream = label.clone();
            runtime::call(py, &label, async move {
                // Started on the bridge's runtime, which its connection runs on.
                let events = gateway.dyn_start().map_err(Failure::from)?;
                Ok(PythonStream::fed(feed_of(events), &for_stream))
            })
        })
    }

    /// An awaitable of whether the gateway got connected: False once it
    /// stands where it will not without a new start, or once Python let go
    /// of the gateway, which its end stops.
    fn connected<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let label = self.label.clone();
        guarded(py, &label, || {
            fork::ensure_unforked()?;
            let gateway = Arc::clone(self.held()?);
            let released = self.released.get().cloned();
            let released = released.ok_or_else(|| PyRuntimeError::new_err(RELEASED))?;
            runtime::call(py, &label, async move {
                let connected = released.run_until_cancelled(gateway.dyn_connected());
                Ok(connected.await.unwrap_or(false))
            })
        })
    }

    /// Closes the gateway's connection: an awaitable, done once it is
    /// closed. Its stream of events ends.
    fn stop<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let label = self.label.clone();
        guarded(py, &label, || {
            fork::ensure_unforked()?;
            let gateway = Arc::clone(self.held()?);
            runtime::call(py, &label, async move {
                gateway.dyn_stop().await;
                Ok(())
            })
        })
    }
}

/// A Discord bot, as Python holds it.
#[pyclass(name = "_DiscordBot", frozen, module = "roomkit_providers._native")]
pub(crate) struct PythonDiscordBot {
    bot: Kept<Arc<dyn HeldBot>>,
    name: String,
    label: String,
}

impl std::fmt::Debug for PythonDiscordBot {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PythonDiscordBot")
            .field("bot", &self.name)
            .finish_non_exhaustive()
    }
}

impl PythonDiscordBot {
    /// `bot`, as Python holds it, its failures labelled `label`.
    fn holding(bot: Arc<dyn HeldBot>, label: &str) -> Self {
        Self {
            name: bot.dyn_name().to_owned(),
            label: label.to_owned(),
            bot: Kept::new(bot),
        }
    }

    /// `bot`, the Discord vendor `V`'s, as Python holds it.
    fn of<V: DiscordVendor>(bot: V::Provider) -> Self {
        let bot = BotOf::<V> {
            bot,
            vendor: PhantomData,
        };
        Self::holding(Arc::new(bot), V::LABEL)
    }

    fn held(&self) -> PyResult<&Arc<dyn HeldBot>> {
        let held = self.bot.get();
        held.ok_or_else(|| PyRuntimeError::new_err("the bot was released"))
    }

    /// The awaitable of `call`, a send or a reaction, run under a telemetry
    /// of its own, whose measures of a request cross with what it gave.
    fn measured<'py, F>(&self, py: Python<'py>, call: F) -> PyResult<Bound<'py, PyAny>>
    where
        F: Future<Output = Result<(String, Option<String>), ChannelError>> + Send + 'static,
    {
        let label = self.label.clone();
        let for_error = label.clone();
        runtime::call(py, &label, async move {
            let measures = Arc::new(MockTelemetryProvider::default());
            let given: Arc<dyn TelemetryProvider> = Arc::<MockTelemetryProvider>::clone(&measures);
            let given = with_telemetry(given, call).await;
            let send_ms = measures
                .metrics()
                .into_iter()
                .filter(|(name, ..)| name == SEND_MS)
                .map(|(_, value, _, attributes)| {
                    let named = attributes.get(PROVIDER).and_then(|named| named.as_str());
                    (value, named.unwrap_or_default().to_owned())
                })
                .collect();
            let (given, warning) = match given {
                Ok((json, warning)) => (Ok(json), warning),
                Err(error) => (Err(error), None),
            };
            Ok(Sent {
                given,
                send_ms,
                warning,
                label: for_error,
            })
        })
    }
}

/// For the replay of the recorded cases, never for a host: a gateway as
/// `gateway`, the gateway a host built, was built, connecting to
/// `gateway_url`, a loopback WebSocket fake, and waiting there
/// `guild_ready_timeout` seconds for one more guild before it is ready, in
/// place of discord.py's 2, for a fake that sends READY and its guilds in
/// one write; and the bot beside it, sending to `host:port`, a loopback
/// address, over plain HTTP, each request answered within `read_timeout`
/// seconds, its clock at `clock`; with the bot's waits.
#[pyfunction]
#[expect(
    clippy::too_many_arguments,
    reason = "a replay sets each of them, and they cross as the test gives them"
)]
pub(crate) fn _discord_replaying(
    py: Python<'_>,
    gateway: &PythonDiscordGateway,
    gateway_url: &str,
    guild_ready_timeout: f64,
    host: &str,
    port: u16,
    clock: f64,
    read_timeout: f64,
) -> PyResult<Replayed> {
    let host: IpAddr = host
        .parse()
        .map_err(|_| PyValueError::new_err("a replay's fake is named by its IP address"))?;
    let read = Duration::try_from_secs_f64(read_timeout)
        .map_err(|_| PyValueError::new_err("a replay's timeout is a duration"))?;
    let guild_ready = Duration::try_from_secs_f64(guild_ready_timeout)
        .map_err(|_| PyValueError::new_err("a replay's guild wait is a duration"))?;
    guarded(py, &gateway.label, || {
        let fakes = Fakes {
            gateway_url,
            guild_ready,
            fake: SocketAddr::new(host, port),
            clock,
            read,
        };
        let replayed = gateway.held()?.dyn_replaying(&fakes);
        replayed.map_err(|failure| failure.raised(py))
    })
}

/// A result as JSON, or the provider's failure where it does not write.
fn result_json(result: &impl serde::Serialize) -> Result<String, ChannelError> {
    serde_json::to_string(result).map_err(|_| {
        let said = "the result could not be written as JSON";
        ChannelError::from(ProviderError::from(said.to_owned()))
    })
}

#[pymethods]
impl PythonDiscordBot {
    /// The name `RoomKit` records the bot under: `discord`.
    #[getter]
    fn name(&self) -> &str {
        &self.name
    }

    /// The label the bot's failures carry.
    #[getter]
    fn label(&self) -> &str {
        &self.label
    }

    /// Sends the event `event_json` writes to the channel `to`: an
    /// awaitable of the result as JSON, or of the exception the send raised
    /// in its place, and of each measure of a request it took.
    fn send<'py>(
        &self,
        py: Python<'py>,
        event_json: &str,
        to: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        guarded(py, &self.label, || {
            fork::ensure_unforked()?;
            let bot = Arc::clone(self.held()?);
            let event: RoomEvent = serde_json::from_str(event_json).map_err(|error| {
                let said = format!("the event does not read: {error}");
                Failure::refused(&said, &self.label).raised(py)
            })?;
            self.measured(py, async move {
                let (sent, warning) = bot.dyn_send(&event, &to).await?;
                Ok((result_json(&sent)?, warning))
            })
        })
    }

    /// Adds the reaction `emoji` to the message `message_id` of the channel
    /// `channel_id`: an awaitable of `null`, or of the exception it raised,
    /// and of each measure of a request it took.
    fn send_reaction<'py>(
        &self,
        py: Python<'py>,
        channel_id: String,
        message_id: String,
        emoji: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        guarded(py, &self.label, || {
            fork::ensure_unforked()?;
            let bot = Arc::clone(self.held()?);
            self.measured(py, async move {
                bot.dyn_send_reaction(&channel_id, &message_id, &emoji)
                    .await?;
                Ok(("null".to_owned(), None))
            })
        })
    }

    /// Releases what the bot holds, as Rust's `close()`.
    fn close<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let label = self.label.clone();
        guarded(py, &label, || {
            let bot = Arc::clone(self.held()?);
            runtime::call(py, &label, async move {
                bot.dyn_close().await;
                Ok(())
            })
        })
    }
}

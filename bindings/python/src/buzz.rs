//! A RoomKit Buzz relay source and the provider over it, of any Buzz
//! vendor: one native class holds the source, one the provider, whatever
//! their vendor.
//!
//! The source is a source as a Discord gateway is: started, it gives a
//! stream of its events, each as JSON, which Python reads as it reads a
//! generation's stream (`stream`), and the turns Python takes: the source
//! reads the next event of its relay once Python said it handled the one
//! it handed on, as `RoomKit`'s source awaits its parser, its emit and its
//! callbacks. Each status it sets comes in its order among the events. Its
//! stop is an awaitable; where it stands, and why it stands in error, are
//! read without waiting.
//!
//! A send of the provider crosses as a Discord bot's does: the event as
//! JSON and the recipient go in; the result comes back as JSON, or as the
//! exception the send raised in its place, with the warning `RoomKit`'s
//! provider logs of a request that failed, which Python logs. A reaction,
//! and its removal, cross the same way. No measure is written: `RoomKit`'s
//! provider writes none.
//!
//! A replay drives a source built as the host's was, on the clock and the
//! waits of a script its fake relay plays (`_ReplayScript`).

use std::future::Future;
use std::marker::PhantomData;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyTuple;
use roomkit::ChannelError;
use roomkit::providers::buzz::BuzzRelayProvider;
use roomkit_ai::ProviderError;
use roomkit_core::model::{ChannelId, RoomEvent};
use roomkit_providers_buzz::{BuzzReplay, BuzzTurns};
use roomkit_providers_client::items::{Yielder, items, next};

use super::buzz_vendor::{BuzzVendor, Call, Events, Warned};
use super::errors::{Failure, guarded};
use super::fork::{self, Kept};
use super::provider::written;
use super::runtime;
use super::sms::raised;
use super::stream::{Feed, PythonStream};

/// How a source is built beside its configuration: Python's arguments.
#[derive(Clone, Debug)]
pub(crate) struct Setup {
    /// The channel its messages arrive on: Python's `channel_id`.
    pub(crate) channel_id: ChannelId,
    /// The relay channel it reads: Python's `relay_channel_id`.
    pub(crate) relay_channel_id: String,
    /// The kinds it subscribes to, where named: Python's `kinds`.
    pub(crate) kinds: Option<Vec<u16>>,
    /// Whether reactions are handed on: Python's `on_event` given.
    pub(crate) reactions: bool,
    /// Whether the events the parser would read are handed on unparsed:
    /// Python's `parser` given.
    pub(crate) own_parser: bool,
}

/// What a send gave, as it crosses: the result as JSON or the error raised
/// in its place, and the warning `RoomKit`'s provider logs of it, if any.
struct Sent {
    given: Result<String, ChannelError>,
    warning: Option<String>,
    label: String,
}

impl<'py> IntoPyObject<'py> for Sent {
    type Target = PyTuple;
    type Output = Bound<'py, PyTuple>;
    type Error = PyErr;

    /// `(result_json, warning)`, the result being the exception itself
    /// where the call failed, Python's class where the error has one.
    fn into_pyobject(self, py: Python<'py>) -> Result<Self::Output, Self::Error> {
        let given = match self.given {
            Ok(json) => json.into_pyobject(py)?.into_any(),
            Err(error) => raised(py, error, &self.label)
                .into_value(py)
                .into_bound(py)
                .into_any(),
        };
        (given, self.warning).into_pyobject(py)
    }
}

/// A boxed future of a held source or provider.
type Boxed<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A Buzz provider as the class holds it, whatever its vendor.
trait HeldProvider: Send + Sync {
    fn dyn_name(&self) -> &str;

    fn dyn_sent<'a>(&'a self, call: Call<'a>) -> Boxed<'a, Result<Warned, ChannelError>>;

    fn dyn_close(&self) -> Boxed<'_, ()>;
}

/// The provider of the Buzz vendor `V`, as the class holds it.
struct ProviderOf<V: BuzzVendor> {
    provider: V::Provider,
    vendor: PhantomData<fn() -> V>,
}

impl<V: BuzzVendor> HeldProvider for ProviderOf<V> {
    fn dyn_name(&self) -> &str {
        self.provider.name()
    }

    fn dyn_sent<'a>(&'a self, call: Call<'a>) -> Boxed<'a, Result<Warned, ChannelError>> {
        V::sent(&self.provider, call)
    }

    fn dyn_close(&self) -> Boxed<'_, ()> {
        Box::pin(self.provider.close())
    }
}

/// A Buzz relay source as the class holds it, whatever its vendor.
trait HeldRelay: Send + Sync {
    fn dyn_name(&self) -> String;

    fn dyn_pubkey(&self) -> String;

    fn dyn_status(&self) -> &'static str;

    fn dyn_error(&self) -> Option<String>;

    fn dyn_owner_commands(&self, handed: bool);

    fn dyn_start(&self) -> Result<(Events, BuzzTurns), ProviderError>;

    fn dyn_stop(&self) -> Boxed<'static, ()>;

    fn dyn_close(&self) -> Boxed<'static, ()>;

    fn dyn_close_now(&self) -> Boxed<'static, ()>;

    fn dyn_until_handled(&self, count: usize) -> Boxed<'_, ()>;

    fn dyn_statuses_handed(&self) -> usize;

    fn dyn_provider(&self) -> Arc<dyn HeldProvider>;

    fn dyn_replaying(
        &self,
        script: &BuzzReplay,
        read: Duration,
    ) -> Result<PythonBuzzRelay, ProviderError>;
}

/// The source of the Buzz vendor `V`, as the class holds it.
struct Holding<V: BuzzVendor> {
    relay: V::Relay,
    vendor: PhantomData<fn() -> V>,
}

impl<V: BuzzVendor> HeldRelay for Holding<V> {
    fn dyn_name(&self) -> String {
        V::name(&self.relay)
    }

    fn dyn_pubkey(&self) -> String {
        V::pubkey(&self.relay)
    }

    fn dyn_status(&self) -> &'static str {
        V::status(&self.relay)
    }

    fn dyn_error(&self) -> Option<String> {
        V::error(&self.relay)
    }

    fn dyn_owner_commands(&self, handed: bool) {
        V::owner_commands(&self.relay, handed);
    }

    fn dyn_start(&self) -> Result<(Events, BuzzTurns), ProviderError> {
        V::start(&self.relay)
    }

    fn dyn_stop(&self) -> Boxed<'static, ()> {
        V::stop(&self.relay)
    }

    fn dyn_close(&self) -> Boxed<'static, ()> {
        V::close(&self.relay)
    }

    fn dyn_close_now(&self) -> Boxed<'static, ()> {
        V::close_now(&self.relay)
    }

    fn dyn_until_handled(&self, count: usize) -> Boxed<'_, ()> {
        V::until_handled(&self.relay, count)
    }

    fn dyn_statuses_handed(&self) -> usize {
        V::statuses_handed(&self.relay)
    }

    fn dyn_provider(&self) -> Arc<dyn HeldProvider> {
        Arc::new(ProviderOf::<V> {
            provider: V::provider(&self.relay),
            vendor: PhantomData,
        })
    }

    fn dyn_replaying(
        &self,
        script: &BuzzReplay,
        read: Duration,
    ) -> Result<PythonBuzzRelay, ProviderError> {
        let relay = V::replaying(&self.relay, script, read)?;
        Ok(PythonBuzzRelay::holding::<V>(relay))
    }
}

/// A source's events as the stream Python reads crosses them: each as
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

/// A Buzz relay source, as Python holds it.
#[pyclass(name = "_BuzzRelay", frozen, module = "roomkit_providers._native")]
pub(crate) struct PythonBuzzRelay {
    relay: Kept<Arc<dyn HeldRelay>>,
    name: String,
    pubkey: String,
    label: String,
}

impl std::fmt::Debug for PythonBuzzRelay {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PythonBuzzRelay")
            .field("relay", &self.name)
            .finish_non_exhaustive()
    }
}

impl PythonBuzzRelay {
    /// `relay`, the Buzz vendor `V`'s, as Python holds it.
    pub(crate) fn holding<V: BuzzVendor>(relay: V::Relay) -> Self {
        let relay: Arc<dyn HeldRelay> = Arc::new(Holding::<V> {
            relay,
            vendor: PhantomData,
        });
        Self {
            name: relay.dyn_name(),
            pubkey: relay.dyn_pubkey(),
            label: V::LABEL.to_owned(),
            relay: Kept::new(relay),
        }
    }

    fn held(&self) -> PyResult<&Arc<dyn HeldRelay>> {
        let held = self.relay.get();
        held.ok_or_else(|| PyRuntimeError::new_err("the source was released"))
    }
}

#[pymethods]
impl PythonBuzzRelay {
    /// The source's name: `buzz:<channel_id>`.
    #[getter]
    fn name(&self) -> &str {
        &self.name
    }

    /// The agent's public key, in hex.
    #[getter]
    fn pubkey(&self) -> &str {
        &self.pubkey
    }

    /// The label the source's failures carry.
    #[getter]
    fn label(&self) -> &str {
        &self.label
    }

    /// Where the source stands: `stopped`, `connecting`, `connected`,
    /// `reconnecting` or `error`. Refused in a forked child, which could
    /// find the source's state locked for good.
    #[getter]
    fn status(&self) -> PyResult<&'static str> {
        fork::ensure_unforked()?;
        Ok(self.held()?.dyn_status())
    }

    /// Why the source stands in error, or None. Refused in a forked child,
    /// as `status`.
    #[getter]
    fn error(&self) -> PyResult<Option<String>> {
        fork::ensure_unforked()?;
        Ok(self.held()?.dyn_error())
    }

    /// Hands the owner's commands on from now on, or no more.
    fn set_owner_commands(&self, handed: bool) -> PyResult<()> {
        self.held()?.dyn_owner_commands(handed);
        Ok(())
    }

    /// The provider that sends as the source's agent, while the source is
    /// held.
    fn provider(&self, py: Python<'_>) -> PyResult<PythonBuzzProvider> {
        guarded(py, &self.label, || {
            fork::ensure_unforked()?;
            let provider = self.held()?.dyn_provider();
            Ok(PythonBuzzProvider::holding(provider, &self.label))
        })
    }

    /// Connects the source: an awaitable of the stream of its events, each
    /// as JSON, which ends once the source stops, and of the turns Python
    /// takes; or of the failure of a source started already.
    fn start<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let label = self.label.clone();
        guarded(py, &label, || {
            fork::ensure_unforked()?;
            let relay = Arc::clone(self.held()?);
            let for_stream = label.clone();
            runtime::call(py, &label, async move {
                // Started on the bridge's runtime, which its connection runs on.
                let (events, turns) = relay.dyn_start().map_err(Failure::from)?;
                let stream = PythonStream::fed(feed_of(events), &for_stream);
                Ok((stream, PythonBuzzTurns { turns }))
            })
        })
    }

    /// Stops the source, its goodbye said: an awaitable, done once it is
    /// stopped. Its stream of events ends. The stop begins here, at the
    /// call: it runs to its end whether the awaitable is awaited,
    /// cancelled or dropped, as Python's stop closes its client however it
    /// ends.
    fn stop<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let label = self.label.clone();
        guarded(py, &label, || {
            fork::ensure_unforked()?;
            let stopped = self.held()?.dyn_stop();
            runtime::call(py, &label, async move {
                stopped.await;
                Ok(())
            })
        })
    }

    /// Closes the source's connection without its goodbye, as Python's
    /// start closes its client once cancelled: an awaitable, done once it
    /// is closed. Its stream of events ends. Begun at the call, as `stop`.
    fn close<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let label = self.label.clone();
        guarded(py, &label, || {
            fork::ensure_unforked()?;
            let closed = self.held()?.dyn_close();
            runtime::call(py, &label, async move {
                closed.await;
                Ok(())
            })
        })
    }

    /// Closes the source's connection now, as Python's stop closes its
    /// client once cancelled: the end a stop began skips the rest of its
    /// goodbye, ends its subscription and closes; a source no stop ended
    /// closes as `close` does. An awaitable, done once it is closed. Begun
    /// at the call, as `stop`.
    fn close_now<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let label = self.label.clone();
        guarded(py, &label, || {
            fork::ensure_unforked()?;
            let closed = self.held()?.dyn_close_now();
            runtime::call(py, &label, async move {
                closed.await;
                Ok(())
            })
        })
    }

    /// For the replay of the recorded cases, never for a host: an
    /// awaitable, done once the source handled `count` events of its
    /// subscriptions since it was built.
    fn until_handled<'py>(&self, py: Python<'py>, count: usize) -> PyResult<Bound<'py, PyAny>> {
        let label = self.label.clone();
        guarded(py, &label, || {
            let relay = Arc::clone(self.held()?);
            runtime::call(py, &label, async move {
                relay.dyn_until_handled(count).await;
                Ok(())
            })
        })
    }

    /// For the replay of the recorded cases, never for a host: how many
    /// statuses the source handed on since it was built, which the replay
    /// waits for Python to have told before it stops the source.
    fn statuses_handed(&self, py: Python<'_>) -> PyResult<usize> {
        guarded(py, &self.label, || Ok(self.held()?.dyn_statuses_handed()))
    }
}

/// What Python says of each event a started source handed on, once it
/// handled it.
#[pyclass(name = "_BuzzTurns", frozen, module = "roomkit_providers._native")]
#[derive(Debug)]
pub(crate) struct PythonBuzzTurns {
    turns: BuzzTurns,
}

#[pymethods]
impl PythonBuzzTurns {
    /// The event handed on last is handled: the source reads the next. A
    /// `failure`, the words of what failed handling it, fails the
    /// connection: the source stands in error and connects again.
    #[pyo3(signature = (failure = None))]
    fn handled(&self, failure: Option<String>) {
        self.turns.handled(failure);
    }
}

/// A Buzz provider, as Python holds it.
#[pyclass(name = "_BuzzProvider", frozen, module = "roomkit_providers._native")]
pub(crate) struct PythonBuzzProvider {
    provider: Kept<Arc<dyn HeldProvider>>,
    name: String,
    label: String,
}

impl std::fmt::Debug for PythonBuzzProvider {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PythonBuzzProvider")
            .field("provider", &self.name)
            .finish_non_exhaustive()
    }
}

impl PythonBuzzProvider {
    /// `provider`, as Python holds it, its failures labelled `label`.
    fn holding(provider: Arc<dyn HeldProvider>, label: &str) -> Self {
        Self {
            name: provider.dyn_name().to_owned(),
            label: label.to_owned(),
            provider: Kept::new(provider),
        }
    }

    fn held(&self) -> PyResult<&Arc<dyn HeldProvider>> {
        let held = self.provider.get();
        held.ok_or_else(|| PyRuntimeError::new_err("the provider was released"))
    }

    /// The awaitable of what `call` builds, a call of the provider.
    fn sent<'py, F>(&self, py: Python<'py>, call: F) -> PyResult<Bound<'py, PyAny>>
    where
        F: for<'a> FnOnce(&'a dyn HeldProvider) -> Boxed<'a, Result<Warned, ChannelError>>
            + Send
            + 'static,
    {
        let label = self.label.clone();
        let for_error = label.clone();
        guarded(py, &label, || {
            fork::ensure_unforked()?;
            let provider = Arc::clone(self.held()?);
            runtime::call(py, &label, async move {
                let warned = call(provider.as_ref()).await;
                let (given, warning) = match warned {
                    Ok((result, warning)) => (result_json(&result), warning),
                    Err(error) => (Err(error), None),
                };
                Ok(Sent {
                    given,
                    warning,
                    label: for_error,
                })
            })
        })
    }
}

/// A result as JSON, or the provider's failure where it does not write.
fn result_json(result: &impl serde::Serialize) -> Result<String, ChannelError> {
    serde_json::to_string(result).map_err(|_| {
        let said = "the result could not be written as JSON";
        ChannelError::from(ProviderError::from(said.to_owned()))
    })
}

#[pymethods]
impl PythonBuzzProvider {
    /// The name `RoomKit` records the provider under: `buzz`.
    #[getter]
    fn name(&self) -> &str {
        &self.name
    }

    /// The label the provider's failures carry.
    #[getter]
    fn label(&self) -> &str {
        &self.label
    }

    /// Sends the event `event_json` writes to the Buzz channel `to`: an
    /// awaitable of the result as JSON, or of the exception the send raised
    /// in its place, and of the warning `RoomKit`'s provider logs of it.
    fn send<'py>(
        &self,
        py: Python<'py>,
        event_json: &str,
        to: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let event: RoomEvent = serde_json::from_str(event_json).map_err(|error| {
            let said = format!("the event does not read: {error}");
            Failure::refused(&said, &self.label).raised(py)
        })?;
        self.sent(py, move |provider| {
            Box::pin(async move { provider.dyn_sent(Call::Send(&event, &to)).await })
        })
    }

    /// Adds the reaction `emoji` to the relay event `target_event_id`, as
    /// [`send`](Self::send) sends.
    fn send_reaction<'py>(
        &self,
        py: Python<'py>,
        target_event_id: String,
        emoji: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        self.sent(py, move |provider| {
            Box::pin(async move {
                let call = Call::SendReaction(&target_event_id, &emoji);
                provider.dyn_sent(call).await
            })
        })
    }

    /// Retracts the agent's reaction `reaction_event_id`, as
    /// [`send`](Self::send) sends.
    fn remove_reaction<'py>(
        &self,
        py: Python<'py>,
        reaction_event_id: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        self.sent(py, move |provider| {
            Box::pin(async move {
                let call = Call::RemoveReaction(&reaction_event_id);
                provider.dyn_sent(call).await
            })
        })
    }

    /// Releases what the provider holds, as Rust's `close()`.
    fn close<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let label = self.label.clone();
        guarded(py, &label, || {
            let provider = Arc::clone(self.held()?);
            runtime::call(py, &label, async move {
                provider.dyn_close().await;
                Ok(())
            })
        })
    }
}

/// For the replay of the recorded cases, never for a host: the clock and
/// the waits of a source a replay drives, which its fake relay plays.
#[pyclass(name = "_ReplayScript", frozen, module = "roomkit_providers._native")]
#[derive(Debug)]
pub(crate) struct PythonBuzzReplay {
    replay: BuzzReplay,
}

/// The label of a replay's failures.
const REPLAY: &str = "buzz";

#[pymethods]
impl PythonBuzzReplay {
    /// The fake is ready for the connection `connection`, the first 0.
    fn ready_for(&self, connection: usize) {
        self.replay.ready_for(connection);
    }

    /// An awaitable, done once the source asked for more than `count`
    /// backoffs.
    fn until_backed_off<'py>(&self, py: Python<'py>, count: usize) -> PyResult<Bound<'py, PyAny>> {
        let replay = self.replay.clone();
        runtime::call(py, REPLAY, async move {
            replay.until_backed_off(count).await;
            Ok(())
        })
    }

    /// The fake took a connection whose script lets `beats` heartbeats
    /// through.
    fn connected(&self, beats: usize) {
        self.replay.connected(beats);
    }

    /// The fake gives no answer to the event `event_id`, or to the AUTH
    /// where it is None.
    #[pyo3(signature = (event_id = None))]
    fn not_answering(&self, event_id: Option<String>) {
        self.replay.not_answering(event_id);
    }

    /// The connection lasted `seconds` more on the source's monotonic
    /// clock.
    fn lasted(&self, seconds: f64) {
        self.replay.lasted(seconds);
    }

    /// The last connection's script is all played.
    fn played(&self) {
        self.replay.played();
    }

    /// Holds each wait for an answer until the source stopped.
    fn hold_answers(&self) {
        self.replay.hold_answers();
    }

    /// The source stopped.
    fn stopped(&self) {
        self.replay.stopped();
    }

    /// An awaitable, done once the source stopped.
    fn until_stopped<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let replay = self.replay.clone();
        runtime::call(py, REPLAY, async move {
            replay.until_stopped().await;
            Ok(())
        })
    }

    /// An awaitable, done once the source waits for its next heartbeat for
    /// ever.
    fn until_heartbeat_parked<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let replay = self.replay.clone();
        runtime::call(py, REPLAY, async move {
            replay.until_heartbeat_parked().await;
            Ok(())
        })
    }

    /// An awaitable, done once the script is all played and the source
    /// waits for ever: for a backoff, or in its presence loop where it
    /// announces itself (`presence`).
    fn finished<'py>(&self, py: Python<'py>, presence: bool) -> PyResult<Bound<'py, PyAny>> {
        let replay = self.replay.clone();
        runtime::call(py, REPLAY, async move {
            replay.finished(presence).await;
            Ok(())
        })
    }

    /// The waits the source asked for, in order: their seconds and what
    /// asked them.
    fn waits(&self) -> Vec<(f64, &'static str)> {
        self.replay.waits()
    }
}

/// For the replay of the recorded cases, never for a host: a source as
/// `source`, the source a host built, was built, its clock at `clock`,
/// seconds since 1970, and its waits those of a script of `connections`
/// connections, which the replay's fake relay plays; its bridge's requests
/// each answered within `read_timeout` seconds. With the script.
#[pyfunction]
pub(crate) fn _buzz_replaying(
    py: Python<'_>,
    source: &PythonBuzzRelay,
    connections: usize,
    clock: i64,
    read_timeout: f64,
) -> PyResult<(PythonBuzzRelay, PythonBuzzReplay)> {
    let read = Duration::try_from_secs_f64(read_timeout)
        .map_err(|_| PyValueError::new_err("a replay's timeout is a duration"))?;
    guarded(py, &source.label, || {
        let script = BuzzReplay::new(connections, clock);
        let replayed = source.held()?.dyn_replaying(&script, read);
        let replayed = replayed.map_err(|error| Failure::from(error).raised(py))?;
        Ok((replayed, PythonBuzzReplay { replay: script }))
    })
}

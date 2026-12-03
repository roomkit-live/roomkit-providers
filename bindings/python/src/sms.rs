//! A RoomKit SMS provider over any SMS provider of the contract (RFC
//! Appendix A.1): one native class holds it, whatever its vendor.
//!
//! A send crosses as an email provider's does: the event as JSON, the
//! recipient and the sender go in; the result comes back as JSON, or the
//! package's exception for an error the provider raised in its place, with
//! how long the provider's request took when it measured one
//! (`roomkit.delivery.send_ms`, read on a telemetry of the call's own).
//!
//! A signature check and a webhook the provider reads do not wait: each
//! crosses as a plain call, and what it refuses as the exception Python's
//! raises in its place, `ValueError`, `TypeError` or `NotImplementedError`.
//! The first part of a split MMS is kept here and timed by the package, on
//! its caller's event loop, as Python's provider times it: the provider
//! starts no timer of its own.

use std::future::Future;
use std::marker::PhantomData;
use std::pin::Pin;
use std::sync::Arc;

use pyo3::exceptions::{PyNotImplementedError, PyRuntimeError, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyTuple;
use roomkit::providers::sms::{SendOptions, SmsProvider};
use roomkit::telemetry::{MockTelemetryProvider, TelemetryProvider, with_telemetry};
use roomkit::{ChannelError, ClassedError, RoomKitError};
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_core::model::{ChannelId, InboundMessage, Metadata, ProviderResult, RoomEvent};

use super::errors::{Failure, guarded};
use super::fork::{self, Kept};
use super::provider::written;
use super::runtime;
use super::sms_vendor::{Options, Parsed, SmsVendor, TimedOut, object};

/// The measure a send writes of its request.
const SEND_MS: &str = "roomkit.delivery.send_ms";

/// What a send gave, as it crosses: the result as JSON or the failure
/// raised in its place, and how long each request the provider measured
/// took, in milliseconds, in order: a text sent in parts measures each.
struct Sent {
    given: Result<String, Failure>,
    send_ms: Vec<f64>,
}

impl<'py> IntoPyObject<'py> for Sent {
    type Target = PyTuple;
    type Output = Bound<'py, PyTuple>;
    type Error = PyErr;

    /// `(result_json, send_ms)`, the result being the exception itself
    /// where the send failed: Python raises it once the measures are
    /// written.
    fn into_pyobject(self, py: Python<'py>) -> Result<Self::Output, Self::Error> {
        let given = match self.given {
            Ok(json) => json.into_pyobject(py)?.into_any(),
            Err(failure) => failure.raised(py).into_value(py).into_bound(py).into_any(),
        };
        (given, self.send_ms).into_pyobject(py)
    }
}

/// A send of a held provider, as a boxed future.
type Sending<'a> = Pin<Box<dyn Future<Output = Result<ProviderResult, ChannelError>> + Send + 'a>>;

/// An SMS provider as the class holds it, whatever its vendor.
trait HeldSms: Send + Sync {
    fn dyn_name(&self) -> &str;

    fn dyn_from_number(&self) -> &str;

    fn dyn_send<'a>(
        &'a self,
        event: &'a RoomEvent,
        to: &'a str,
        options: SendOptions,
    ) -> Sending<'a>;

    fn dyn_verified(
        &self,
        payload: &[u8],
        signature: &str,
        options: &Options,
        now: Option<f64>,
    ) -> Result<bool, ChannelError>;

    fn dyn_untimed(
        &self,
        payload: &Metadata,
        channel_id: &ChannelId,
    ) -> Option<Result<Parsed, RoomKitError>>;

    fn dyn_timed_out(&self, key: &str) -> Option<TimedOut>;

    fn dyn_close(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>>;
}

/// The provider of the SMS vendor `V`, as the class holds it.
struct Holding<V: SmsVendor> {
    provider: V::Provider,
    vendor: PhantomData<fn() -> V>,
}

impl<V: SmsVendor> HeldSms for Holding<V> {
    fn dyn_name(&self) -> &str {
        self.provider.name()
    }

    fn dyn_from_number(&self) -> &str {
        self.provider.from_number()
    }

    fn dyn_send<'a>(
        &'a self,
        event: &'a RoomEvent,
        to: &'a str,
        options: SendOptions,
    ) -> Sending<'a> {
        Box::pin(self.provider.send(event, to, options))
    }

    fn dyn_verified(
        &self,
        payload: &[u8],
        signature: &str,
        options: &Options,
        now: Option<f64>,
    ) -> Result<bool, ChannelError> {
        V::verified(&self.provider, payload, signature, options, now)
    }

    fn dyn_untimed(
        &self,
        payload: &Metadata,
        channel_id: &ChannelId,
    ) -> Option<Result<Parsed, RoomKitError>> {
        V::untimed(&self.provider, payload, channel_id)
    }

    fn dyn_timed_out(&self, key: &str) -> Option<TimedOut> {
        V::timed_out(&self.provider, key)
    }

    fn dyn_close(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(self.provider.close())
    }
}

/// An SMS provider, as Python holds it.
#[pyclass(name = "_SmsProvider", frozen, module = "roomkit_providers._native")]
pub(crate) struct PythonSmsProvider {
    provider: Kept<Arc<dyn HeldSms>>,
    name: String,
    from_number: String,
    label: String,
}

impl std::fmt::Debug for PythonSmsProvider {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PythonSmsProvider")
            .field("provider", &self.name)
            .finish_non_exhaustive()
    }
}

impl PythonSmsProvider {
    /// `provider`, the SMS vendor `V`'s, as Python holds it.
    pub(crate) fn holding<V: SmsVendor>(provider: V::Provider) -> Self {
        let provider: Arc<dyn HeldSms> = Arc::new(Holding::<V> {
            provider,
            vendor: PhantomData,
        });
        Self {
            name: provider.dyn_name().to_owned(),
            from_number: provider.dyn_from_number().to_owned(),
            label: V::LABEL.to_owned(),
            provider: Kept::new(provider),
        }
    }

    /// The name the provider goes by.
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    fn held(&self) -> PyResult<&Arc<dyn HeldSms>> {
        let held = self.provider.get();
        held.ok_or_else(|| PyRuntimeError::new_err("the provider was released"))
    }
}

/// The failure `error`, what a send raised in place of a result, as the
/// package's exception: a provider's failure as it is, any other in its
/// words, for the provider labelled `label`.
fn failure_of(error: ChannelError, label: &str) -> Failure {
    match error.downcast::<ProviderError>() {
        Ok(error) => Failure::from(*error),
        Err(other) => {
            let options = ProviderErrorOptions {
                provider: label.to_owned(),
                ..ProviderErrorOptions::default()
            };
            Failure::from(ProviderError::new(other.to_string(), options))
        }
    }
}

/// `error`, what a call that does not wait refused, as the exception
/// Python's raises in its place: `ValueError` and `TypeError` for the
/// core's of those names, Python's own class for an error that names one
/// (`NotImplementedError`), the package's exception for a provider's
/// failure, and a `RuntimeError` for any other, all in their words, for the
/// provider labelled `label`.
pub(crate) fn raised(py: Python<'_>, error: ChannelError, label: &str) -> PyErr {
    if let Some(error) = error.downcast_ref::<RoomKitError>() {
        if let RoomKitError::Value(said) = error {
            return PyValueError::new_err(said.clone());
        }
        if let RoomKitError::Type(said) = error {
            return PyTypeError::new_err(said.clone());
        }
        return PyRuntimeError::new_err(error.to_string());
    }
    if let Some(classed) = error.downcast_ref::<ClassedError>() {
        let said = classed.error().to_string();
        return match classed.class() {
            "NotImplementedError" => PyNotImplementedError::new_err(said),
            "ValueError" => PyValueError::new_err(said),
            "TypeError" => PyTypeError::new_err(said),
            _ => PyRuntimeError::new_err(said),
        };
    }
    match error.downcast::<ProviderError>() {
        Ok(error) => Failure::from(*error).raised(py),
        Err(other) => {
            let options = ProviderErrorOptions {
                provider: label.to_owned(),
                ..ProviderErrorOptions::default()
            };
            Failure::from(ProviderError::new(other.to_string(), options)).raised(py)
        }
    }
}

#[pymethods]
impl PythonSmsProvider {
    #[getter(name)]
    fn said_name(&self) -> &str {
        &self.name
    }

    /// The label the provider's failures carry.
    #[getter]
    fn label(&self) -> &str {
        &self.label
    }

    /// The number a message is sent from when its send names none.
    #[getter(from_number)]
    fn said_from_number(&self) -> &str {
        &self.from_number
    }

    /// Sends the event `event_json` writes to `to`, from `from_`: an
    /// awaitable of the result as JSON, or of the exception the send failed
    /// with, and of how long each request the provider measured took, in
    /// milliseconds, in order.
    #[pyo3(signature = (event_json, to, from_=None))]
    fn send<'py>(
        &self,
        py: Python<'py>,
        event_json: &str,
        to: String,
        from_: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let label = self.label.clone();
        guarded(py, &label, || {
            fork::ensure_unforked()?;
            let provider = Arc::clone(self.held()?);
            let event: RoomEvent = serde_json::from_str(event_json).map_err(|error| {
                Failure::refused(&format!("the event does not read: {error}"), &label).raised(py)
            })?;
            let options = SendOptions { from_ };
            let for_failure = label.clone();
            runtime::call(py, &label, async move {
                let measures = Arc::new(MockTelemetryProvider::default());
                let given: Arc<dyn TelemetryProvider> =
                    Arc::<MockTelemetryProvider>::clone(&measures);
                let sent = with_telemetry(given, provider.dyn_send(&event, &to, options)).await;
                let send_ms = measures
                    .metrics()
                    .into_iter()
                    .filter_map(|(name, value, ..)| (name == SEND_MS).then_some(value))
                    .collect();
                let given = sent
                    .map_err(|error| failure_of(error, &for_failure))
                    .and_then(|result| written(&result, "the result"));
                Ok(Sent { given, send_ms })
            })
        })
    }

    /// Whether `signature` signs `payload`, as the vendor's
    /// `verify_signature` decides it, `options_json` holding its other
    /// arguments by name.
    fn verify_signature(
        &self,
        py: Python<'_>,
        payload: &[u8],
        signature: &str,
        options_json: &str,
    ) -> PyResult<bool> {
        self.verified(py, payload, signature, options_json, None)
    }

    /// For the replay of the recorded cases, never for a host:
    /// [`verify_signature`](Self::verify_signature) with the clock at
    /// `now`, in seconds since 1970, for a check that reads one.
    fn _verify_signature_at(
        &self,
        py: Python<'_>,
        payload: &[u8],
        signature: &str,
        options_json: &str,
        now: f64,
    ) -> PyResult<bool> {
        self.verified(py, payload, signature, options_json, Some(now))
    }

    /// The webhook `payload_json` received on `channel_id`, as a provider
    /// that joins a split MMS reads it with no timer: `(message_json,
    /// None)`; `(message_json, key)` for a second part joined with the
    /// first kept under `key`; or `(None, key)` for a first part kept under
    /// `key`.
    fn parse_inbound(
        &self,
        py: Python<'_>,
        payload_json: &str,
        channel_id: &str,
    ) -> PyResult<(Option<String>, Option<String>)> {
        guarded(py, &self.label, || {
            fork::ensure_unforked()?;
            let payload = object(payload_json, "payload")?;
            let channel_id = ChannelId::new(channel_id)
                .map_err(|error| PyValueError::new_err(error.to_string()))?;
            let Some(parsed) = self.held()?.dyn_untimed(&payload, &channel_id) else {
                return Err(PyNotImplementedError::new_err(format!(
                    "{} joins no split MMS",
                    self.name
                )));
            };
            match parsed.map_err(|error| raised(py, ChannelError::from(error), &self.label))? {
                Parsed::Message(message) => Ok((Some(message_json(py, &message)?), None)),
                Parsed::Joined(message, key) => Ok((Some(message_json(py, &message)?), Some(key))),
                Parsed::Kept(key) => Ok((None, Some(key))),
            }
        })
    }

    /// The first part kept under `key`, taken out once its time passed: the
    /// message of its text alone as JSON, with its sender as the webhook has
    /// it (None where it has none), or None once it is no longer kept.
    fn take_timed_out(
        &self,
        py: Python<'_>,
        key: &str,
    ) -> PyResult<Option<(String, Option<String>)>> {
        guarded(py, &self.label, || {
            let Some(expired) = self.held()?.dyn_timed_out(key) else {
                return Ok(None);
            };
            let message = expired
                .message
                .map_err(|error| raised(py, ChannelError::from(error), &self.label))?;
            Ok(Some((message_json(py, &message)?, expired.sender)))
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

impl PythonSmsProvider {
    /// Whether `signature` signs `payload`, the clock at `now` where a
    /// replay stops it.
    fn verified(
        &self,
        py: Python<'_>,
        payload: &[u8],
        signature: &str,
        options_json: &str,
        now: Option<f64>,
    ) -> PyResult<bool> {
        guarded(py, &self.label, || {
            fork::ensure_unforked()?;
            let options = object(options_json, "the options")?;
            let held = self.held()?;
            held.dyn_verified(payload, signature, &options, now)
                .map_err(|error| raised(py, error, &self.label))
        })
    }
}

/// `message` as JSON text.
fn message_json(py: Python<'_>, message: &InboundMessage) -> PyResult<String> {
    written(message, "the message").map_err(|failure| failure.raised(py))
}

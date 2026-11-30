//! A RoomKit RCS provider over any RCS provider of the contract (RFC
//! Appendix A.7): one native class holds it, whatever its vendor.
//!
//! A send crosses as an SMS provider's does: the event as JSON, the
//! recipient and the fallback setting go in; the `RCSDeliveryResult` comes
//! back as JSON, or the package's exception for an error the provider
//! raised in its place, with how long each request it measured took
//! (`roomkit.delivery.send_ms`, read on a telemetry of the call's own). A
//! check of a number's capability waits too: its answer comes back, or the
//! exception Python's raises in its place (`NotImplementedError` for a
//! vendor that checks none). A signature check does not wait.

use std::future::Future;
use std::marker::PhantomData;
use std::pin::Pin;
use std::sync::Arc;

use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;
use pyo3::types::PyTuple;
use roomkit::ChannelError;
use roomkit::providers::rcs::{RcsDeliveryResult, RcsProvider, SendOptions};
use roomkit::telemetry::{MockTelemetryProvider, TelemetryProvider, with_telemetry};
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_core::model::RoomEvent;

use super::errors::{Failure, guarded};
use super::fork::{self, Kept};
use super::provider::written;
use super::rcs_vendor::RcsVendor;
use super::runtime;
use super::sms::raised;
use super::sms_vendor::{Options, object};

/// The measure a send writes of its request.
const SEND_MS: &str = "roomkit.delivery.send_ms";

/// What a send gave, as it crosses: the result as JSON or the failure
/// raised in its place, and how long each request the provider measured
/// took, in milliseconds, in order.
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

/// What a check of a number gave, as it crosses: its answer, or the
/// exception Python's raises in its place, which Python raises.
struct Checked {
    given: Result<bool, ChannelError>,
    label: String,
}

impl<'py> IntoPyObject<'py> for Checked {
    type Target = PyAny;
    type Output = Bound<'py, PyAny>;
    type Error = PyErr;

    fn into_pyobject(self, py: Python<'py>) -> Result<Self::Output, Self::Error> {
        match self.given {
            Ok(answer) => Ok(answer.into_pyobject(py)?.to_owned().into_any()),
            Err(error) => {
                let raised = raised(py, error, &self.label);
                Ok(raised.into_value(py).into_bound(py).into_any())
            }
        }
    }
}

/// A future of a held provider's call.
type Calling<'a, T> = Pin<Box<dyn Future<Output = Result<T, ChannelError>> + Send + 'a>>;

/// An RCS provider as the class holds it, whatever its vendor.
trait HeldRcs: Send + Sync {
    fn dyn_name(&self) -> &str;

    fn dyn_sender_id(&self) -> &str;

    fn dyn_supports_fallback(&self) -> bool;

    fn dyn_send<'a>(
        &'a self,
        event: &'a RoomEvent,
        to: &'a str,
        options: SendOptions,
    ) -> Calling<'a, RcsDeliveryResult>;

    fn dyn_check_capability<'a>(&'a self, phone_number: &'a str) -> Calling<'a, bool>;

    fn dyn_verified(
        &self,
        payload: &[u8],
        signature: &str,
        options: &Options,
        now: Option<f64>,
    ) -> Result<bool, ChannelError>;

    fn dyn_close(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>>;
}

/// The provider of the RCS vendor `V`, as the class holds it.
struct Holding<V: RcsVendor> {
    provider: V::Provider,
    vendor: PhantomData<fn() -> V>,
}

impl<V: RcsVendor> HeldRcs for Holding<V> {
    fn dyn_name(&self) -> &str {
        self.provider.name()
    }

    fn dyn_sender_id(&self) -> &str {
        self.provider.sender_id()
    }

    fn dyn_supports_fallback(&self) -> bool {
        self.provider.supports_fallback()
    }

    fn dyn_send<'a>(
        &'a self,
        event: &'a RoomEvent,
        to: &'a str,
        options: SendOptions,
    ) -> Calling<'a, RcsDeliveryResult> {
        Box::pin(self.provider.send(event, to, options))
    }

    fn dyn_check_capability<'a>(&'a self, phone_number: &'a str) -> Calling<'a, bool> {
        Box::pin(self.provider.check_capability(phone_number))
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

    fn dyn_close(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(self.provider.close())
    }
}

/// An RCS provider, as Python holds it.
#[pyclass(name = "_RcsProvider", frozen, module = "roomkit_providers._native")]
pub(crate) struct PythonRcsProvider {
    provider: Kept<Arc<dyn HeldRcs>>,
    name: String,
    sender_id: String,
    supports_fallback: bool,
    label: String,
}

impl std::fmt::Debug for PythonRcsProvider {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PythonRcsProvider")
            .field("provider", &self.name)
            .finish_non_exhaustive()
    }
}

impl PythonRcsProvider {
    /// `provider`, the RCS vendor `V`'s, as Python holds it.
    pub(crate) fn holding<V: RcsVendor>(provider: V::Provider) -> Self {
        let provider: Arc<dyn HeldRcs> = Arc::new(Holding::<V> {
            provider,
            vendor: PhantomData,
        });
        Self {
            name: provider.dyn_name().to_owned(),
            sender_id: provider.dyn_sender_id().to_owned(),
            supports_fallback: provider.dyn_supports_fallback(),
            label: V::LABEL.to_owned(),
            provider: Kept::new(provider),
        }
    }

    /// The name the provider goes by.
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    fn held(&self) -> PyResult<&Arc<dyn HeldRcs>> {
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

#[pymethods]
impl PythonRcsProvider {
    #[getter(name)]
    fn said_name(&self) -> &str {
        &self.name
    }

    /// The label the provider's failures carry.
    #[getter]
    fn label(&self) -> &str {
        &self.label
    }

    /// The sender or agent the provider sends as.
    #[getter(sender_id)]
    fn said_sender_id(&self) -> &str {
        &self.sender_id
    }

    /// Whether the provider can fall back to SMS.
    #[getter(supports_fallback)]
    fn said_supports_fallback(&self) -> bool {
        self.supports_fallback
    }

    /// Sends the event `event_json` writes to `to`, allowed to fall back to
    /// SMS when `fallback`: an awaitable of the result as JSON, or of the
    /// exception the send failed with, and of how long each request the
    /// provider measured took, in milliseconds, in order.
    #[pyo3(signature = (event_json, to, fallback=true))]
    fn send<'py>(
        &self,
        py: Python<'py>,
        event_json: &str,
        to: String,
        fallback: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let label = self.label.clone();
        guarded(py, &label, || {
            fork::ensure_unforked()?;
            let provider = Arc::clone(self.held()?);
            let event: RoomEvent = serde_json::from_str(event_json).map_err(|error| {
                Failure::refused(&format!("the event does not read: {error}"), &label).raised(py)
            })?;
            let options = SendOptions { fallback };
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

    /// Whether `phone_number` takes RCS, as the vendor checks it: an
    /// awaitable of the answer, or of the exception Python's raises in its
    /// place.
    fn check_capability<'py>(
        &self,
        py: Python<'py>,
        phone_number: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let label = self.label.clone();
        guarded(py, &label, || {
            fork::ensure_unforked()?;
            let provider = Arc::clone(self.held()?);
            let for_failure = label.clone();
            runtime::call(py, &label, async move {
                let given = provider.dyn_check_capability(&phone_number).await;
                Ok(Checked {
                    given,
                    label: for_failure,
                })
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

impl PythonRcsProvider {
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

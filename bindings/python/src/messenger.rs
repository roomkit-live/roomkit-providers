//! A RoomKit Messenger provider over any Messenger provider of the contract
//! (RFC Appendix A.5): one native class holds it, whatever its vendor.
//!
//! A send crosses as an SMS provider's does: the event as JSON and the
//! recipient go in; the result comes back as JSON, or the package's
//! exception for an error the provider raised in its place, with how long
//! each request it measured took (`roomkit.delivery.send_ms`, read on a
//! telemetry of the call's own). A signature check does not wait; what it
//! refuses crosses as the exception Python's raises in its place.

use std::future::Future;
use std::marker::PhantomData;
use std::pin::Pin;
use std::sync::Arc;

use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;
use pyo3::types::PyTuple;
use roomkit::ChannelError;
use roomkit::providers::messenger::MessengerProvider;
use roomkit::telemetry::{MockTelemetryProvider, TelemetryProvider, with_telemetry};
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_core::model::{ProviderResult, RoomEvent};

use super::errors::{Failure, guarded};
use super::fork::{self, Kept};
use super::messenger_vendor::MessengerVendor;
use super::provider::written;
use super::runtime;
use super::sms::raised;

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

/// A send of a held provider, as a boxed future.
type Sending<'a> = Pin<Box<dyn Future<Output = Result<ProviderResult, ChannelError>> + Send + 'a>>;

/// A Messenger provider as the class holds it, whatever its vendor.
trait HeldMessenger: Send + Sync {
    fn dyn_name(&self) -> &str;

    fn dyn_send<'a>(&'a self, event: &'a RoomEvent, to: &'a str) -> Sending<'a>;

    fn dyn_verified(&self, payload: &[u8], signature: &str) -> Result<bool, ChannelError>;

    fn dyn_close(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>>;
}

/// The provider of the Messenger vendor `V`, as the class holds it.
struct Holding<V: MessengerVendor> {
    provider: V::Provider,
    vendor: PhantomData<fn() -> V>,
}

impl<V: MessengerVendor> HeldMessenger for Holding<V> {
    fn dyn_name(&self) -> &str {
        self.provider.name()
    }

    fn dyn_send<'a>(&'a self, event: &'a RoomEvent, to: &'a str) -> Sending<'a> {
        Box::pin(self.provider.send(event, to))
    }

    fn dyn_verified(&self, payload: &[u8], signature: &str) -> Result<bool, ChannelError> {
        self.provider.verify_signature(payload, signature)
    }

    fn dyn_close(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(self.provider.close())
    }
}

/// A Messenger provider, as Python holds it.
#[pyclass(
    name = "_MessengerProvider",
    frozen,
    module = "roomkit_providers._native"
)]
pub(crate) struct PythonMessengerProvider {
    provider: Kept<Arc<dyn HeldMessenger>>,
    name: String,
    label: String,
}

impl std::fmt::Debug for PythonMessengerProvider {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PythonMessengerProvider")
            .field("provider", &self.name)
            .finish_non_exhaustive()
    }
}

impl PythonMessengerProvider {
    /// `provider`, the Messenger vendor `V`'s, as Python holds it.
    pub(crate) fn holding<V: MessengerVendor>(provider: V::Provider) -> Self {
        let provider: Arc<dyn HeldMessenger> = Arc::new(Holding::<V> {
            provider,
            vendor: PhantomData,
        });
        Self {
            name: provider.dyn_name().to_owned(),
            label: V::LABEL.to_owned(),
            provider: Kept::new(provider),
        }
    }

    /// The name the provider goes by.
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    fn held(&self) -> PyResult<&Arc<dyn HeldMessenger>> {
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
impl PythonMessengerProvider {
    #[getter(name)]
    fn said_name(&self) -> &str {
        &self.name
    }

    /// The label the provider's failures carry.
    #[getter]
    fn label(&self) -> &str {
        &self.label
    }

    /// Sends the event `event_json` writes to `to`: an awaitable of the
    /// result as JSON, or of the exception the send failed with, and of how
    /// long each request the provider measured took, in milliseconds.
    fn send<'py>(
        &self,
        py: Python<'py>,
        event_json: &str,
        to: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let label = self.label.clone();
        guarded(py, &label, || {
            fork::ensure_unforked()?;
            let provider = Arc::clone(self.held()?);
            let event: RoomEvent = serde_json::from_str(event_json).map_err(|error| {
                Failure::refused(&format!("the event does not read: {error}"), &label).raised(py)
            })?;
            let for_failure = label.clone();
            runtime::call(py, &label, async move {
                let measures = Arc::new(MockTelemetryProvider::default());
                let given: Arc<dyn TelemetryProvider> =
                    Arc::<MockTelemetryProvider>::clone(&measures);
                let sent = with_telemetry(given, provider.dyn_send(&event, &to)).await;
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
    /// `verify_signature` decides it.
    fn verify_signature(&self, py: Python<'_>, payload: &[u8], signature: &str) -> PyResult<bool> {
        guarded(py, &self.label, || {
            fork::ensure_unforked()?;
            let held = self.held()?;
            held.dyn_verified(payload, signature)
                .map_err(|error| raised(py, error, &self.label))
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

//! A RoomKit email provider over any email provider of the contract (RFC
//! Appendix A.2): one native class holds it, whatever its vendor.
//!
//! A send crosses as one call: the event as JSON, the recipient, the sender
//! and the subject go in; the result comes back as JSON, or the package's
//! exception for an error the provider raised in its place, with how long
//! the provider's request took when it measured one
//! (`roomkit.delivery.send_ms`, read on a telemetry of the call's own). The
//! Python class writes that measure on the telemetry its channel hands it,
//! then raises the exception if one came: a provider may measure its request
//! and fail after it, as RoomKit's own providers do.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;
use pyo3::types::PyTuple;
use roomkit::ChannelError;
use roomkit::providers::email::{EmailProvider, SendOptions};
use roomkit::telemetry::{MockTelemetryProvider, TelemetryProvider, with_telemetry};
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_core::model::{ProviderResult, RoomEvent};

use super::errors::{Failure, guarded};
use super::fork::{self, Kept};
use super::provider::written;
use super::runtime;

/// The measure a send writes of its request.
const SEND_MS: &str = "roomkit.delivery.send_ms";

/// What a send gave, as it crosses: the result as JSON or the failure
/// raised in its place, and how long the provider's request took, in
/// milliseconds, when it measured one.
struct Sent {
    given: Result<String, Failure>,
    send_ms: Option<f64>,
}

impl<'py> IntoPyObject<'py> for Sent {
    type Target = PyTuple;
    type Output = Bound<'py, PyTuple>;
    type Error = PyErr;

    /// `(result_json, send_ms)`, the result being the exception itself
    /// where the send failed: Python raises it once the measure is written.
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

/// An email provider as the class holds it, whatever its type.
trait HeldEmail: Send + Sync {
    fn dyn_name(&self) -> &str;

    fn dyn_send<'a>(
        &'a self,
        event: &'a RoomEvent,
        to: &'a str,
        options: SendOptions,
    ) -> Sending<'a>;

    fn dyn_close(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>>;
}

impl<P: EmailProvider> HeldEmail for P {
    fn dyn_name(&self) -> &str {
        self.name()
    }

    fn dyn_send<'a>(
        &'a self,
        event: &'a RoomEvent,
        to: &'a str,
        options: SendOptions,
    ) -> Sending<'a> {
        Box::pin(self.send(event, to, options))
    }

    fn dyn_close(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(self.close())
    }
}

/// An email provider, as Python holds it.
#[pyclass(name = "_EmailProvider", frozen, module = "roomkit_providers._native")]
pub(crate) struct PythonEmailProvider {
    provider: Kept<Arc<dyn HeldEmail>>,
    name: String,
    label: String,
}

impl std::fmt::Debug for PythonEmailProvider {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PythonEmailProvider")
            .field("provider", &self.name)
            .finish_non_exhaustive()
    }
}

impl PythonEmailProvider {
    /// `provider` as Python holds it, and `label`, the name its vendor
    /// states its failures carry.
    pub(crate) fn holding(provider: impl EmailProvider, label: &str) -> Self {
        let provider: Arc<dyn HeldEmail> = Arc::new(provider);
        Self {
            name: provider.dyn_name().to_owned(),
            label: label.to_owned(),
            provider: Kept::new(provider),
        }
    }

    /// The name the provider goes by.
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    fn held(&self) -> PyResult<&Arc<dyn HeldEmail>> {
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
impl PythonEmailProvider {
    #[getter(name)]
    fn said_name(&self) -> &str {
        &self.name
    }

    /// The label the provider's failures carry.
    #[getter]
    fn label(&self) -> &str {
        &self.label
    }

    /// Sends the event `event_json` writes to `to`, from `from_` and under
    /// `subject`: an awaitable of the result as JSON, or of the exception
    /// the send failed with, and of how long the provider's request took,
    /// in milliseconds, or None where it measured none.
    #[pyo3(signature = (event_json, to, from_=None, subject=None))]
    fn send<'py>(
        &self,
        py: Python<'py>,
        event_json: &str,
        to: String,
        from_: Option<String>,
        subject: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let label = self.label.clone();
        guarded(py, &label, || {
            fork::ensure_unforked()?;
            let provider = Arc::clone(self.held()?);
            let event: RoomEvent = serde_json::from_str(event_json).map_err(|error| {
                Failure::refused(&format!("the event does not read: {error}"), &label).raised(py)
            })?;
            let options = SendOptions { from_, subject };
            let for_failure = label.clone();
            runtime::call(py, &label, async move {
                let measures = Arc::new(MockTelemetryProvider::default());
                let given: Arc<dyn TelemetryProvider> =
                    Arc::<MockTelemetryProvider>::clone(&measures);
                let sent = with_telemetry(given, provider.dyn_send(&event, &to, options)).await;
                let send_ms = measures
                    .metrics()
                    .into_iter()
                    .rev()
                    .find_map(|(name, value, ..)| (name == SEND_MS).then_some(value));
                let given = sent
                    .map_err(|error| failure_of(error, &for_failure))
                    .and_then(|result| written(&result, "the result"));
                Ok(Sent { given, send_ms })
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

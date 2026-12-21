//! A RoomKit HTTP webhook provider over any HTTP vendor's: one native class
//! holds it, whatever its vendor.
//!
//! The package builds what a send posts, as RoomKit's provider builds it:
//! the body, written by Python's JSON writer, and its headers, which a
//! Python subclass may shape. A post crosses as both; the result comes back
//! as JSON, with how long each request the provider measured took
//! (`roomkit.delivery.send_ms`, read on a telemetry of the call's own).

use std::future::Future;
use std::marker::PhantomData;
use std::pin::Pin;
use std::sync::Arc;

use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;
use pyo3::types::PyTuple;
use roomkit::providers::http::HttpProvider;
use roomkit::telemetry::{MockTelemetryProvider, TelemetryProvider, with_telemetry};
use roomkit_core::model::ProviderResult;

use super::errors::{Failure, guarded};
use super::fork::{self, Kept};
use super::http_vendor::HttpVendor;
use super::provider::written;
use super::runtime;

/// The measure a post writes of its request.
const SEND_MS: &str = "roomkit.delivery.send_ms";

/// What a post gave, as it crosses: the result as JSON or the failure
/// raised in its place, and how long each request the provider measured
/// took, in milliseconds, in order.
struct Posted {
    given: Result<String, Failure>,
    send_ms: Vec<f64>,
}

impl<'py> IntoPyObject<'py> for Posted {
    type Target = PyTuple;
    type Output = Bound<'py, PyTuple>;
    type Error = PyErr;

    /// `(result_json, send_ms)`, the result being the exception itself
    /// where the post failed: Python raises it once the measures are
    /// written.
    fn into_pyobject(self, py: Python<'py>) -> Result<Self::Output, Self::Error> {
        let given = match self.given {
            Ok(json) => json.into_pyobject(py)?.into_any(),
            Err(failure) => failure.raised(py).into_value(py).into_bound(py).into_any(),
        };
        (given, self.send_ms).into_pyobject(py)
    }
}

/// A post of a held provider, as a boxed future.
type Posting<'a> = Pin<Box<dyn Future<Output = ProviderResult> + Send + 'a>>;

/// An HTTP provider as the class holds it, whatever its vendor.
trait HeldHttp: Send + Sync {
    fn dyn_name(&self) -> &str;

    fn dyn_post<'a>(&'a self, body: &'a str, headers: &'a [(String, String)]) -> Posting<'a>;

    fn dyn_close(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>>;
}

/// The provider of the HTTP vendor `V`, as the class holds it.
struct Holding<V: HttpVendor> {
    provider: V::Provider,
    vendor: PhantomData<fn() -> V>,
}

impl<V: HttpVendor> HeldHttp for Holding<V> {
    fn dyn_name(&self) -> &str {
        self.provider.name()
    }

    fn dyn_post<'a>(&'a self, body: &'a str, headers: &'a [(String, String)]) -> Posting<'a> {
        Box::pin(V::post(&self.provider, body, headers))
    }

    fn dyn_close(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(self.provider.close())
    }
}

/// An HTTP provider, as Python holds it.
#[pyclass(name = "_HTTPProvider", frozen, module = "roomkit_providers._native")]
pub(crate) struct PythonHttpProvider {
    provider: Kept<Arc<dyn HeldHttp>>,
    name: String,
    label: String,
}

impl std::fmt::Debug for PythonHttpProvider {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PythonHttpProvider")
            .field("provider", &self.name)
            .finish_non_exhaustive()
    }
}

impl PythonHttpProvider {
    /// `provider`, the HTTP vendor `V`'s, as Python holds it.
    pub(crate) fn holding<V: HttpVendor>(provider: V::Provider) -> Self {
        let provider: Arc<dyn HeldHttp> = Arc::new(Holding::<V> {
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

    fn held(&self) -> PyResult<&Arc<dyn HeldHttp>> {
        let held = self.provider.get();
        held.ok_or_else(|| PyRuntimeError::new_err("the provider was released"))
    }
}

#[pymethods]
impl PythonHttpProvider {
    #[getter(name)]
    fn said_name(&self) -> &str {
        &self.name
    }

    /// The label the provider's failures carry.
    #[getter]
    fn label(&self) -> &str {
        &self.label
    }

    /// Posts `body` with `headers`, the pairs of names and values the
    /// package built, in order: an awaitable of the result as JSON, and of
    /// how long each request the provider measured took, in milliseconds.
    /// Every outcome of the post is a result.
    #[pyo3(signature=(body, headers, asks=None))]
    fn post<'py>(
        &self,
        py: Python<'py>,
        body: String,
        headers: Vec<(String, String)>,
        asks: Option<Bound<'_, crate::tokens::PythonTokenAsks>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let label = self.label.clone();
        guarded(py, &label, || {
            fork::ensure_unforked()?;
            let provider = Arc::clone(self.held()?);
            let asks = asks.map(|asks| asks.get().held()).transpose()?;
            runtime::call(py, &label, async move {
                let measures = Arc::new(MockTelemetryProvider::default());
                let given: Arc<dyn TelemetryProvider> =
                    Arc::<MockTelemetryProvider>::clone(&measures);
                let result = with_telemetry(
                    given,
                    crate::tokens::asking(asks, provider.dyn_post(&body, &headers)),
                )
                .await;
                let send_ms = measures
                    .metrics()
                    .into_iter()
                    .filter_map(|(name, value, ..)| (name == SEND_MS).then_some(value))
                    .collect();
                let given = written(&result, "the result");
                Ok(Posted { given, send_ms })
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

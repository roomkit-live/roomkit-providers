//! The host SDK owns tracer objects, propagators and exporters. Store
//! its spans and non-recording parents in the same registry as Rust.

use std::collections::HashMap;

use pyo3::class::{PyTraverseError, PyVisit};
use pyo3::prelude::*;
use pyo3::types::PyDict;
use roomkit_providers_opentelemetry::bridge::{self, Metric, Spans};

#[pyclass(name = "_OtelSpans", module = "roomkit_providers._native")]
#[derive(Default)]
pub(crate) struct Registry {
    spans: Spans<Py<PyAny>, Py<PyAny>>,
}

#[pymethods]
impl Registry {
    #[new]
    fn new() -> Self {
        Self::default()
    }

    #[staticmethod]
    fn tags(
        kind: &str,
        metadata: &Bound<'_, PyDict>,
        room: Option<&str>,
        session: Option<&str>,
        channel: Option<&str>,
    ) -> PyResult<HashMap<String, String>> {
        Ok(bridge::tags(
            kind,
            &metadata.extract()?,
            room,
            session,
            channel,
        ))
    }

    #[staticmethod]
    fn metric(name: &str, unit: String) -> (bool, String, String) {
        let spec = Metric::new(name, unit);
        (spec.histogram, spec.unit, spec.description)
    }

    fn start(&mut self, id: String, span: Py<PyAny>) {
        self.spans.active.insert(id, span);
    }

    fn active(&self, py: Python<'_>, id: &str) -> Option<Py<PyAny>> {
        self.spans.active.get(id).map(|span| span.clone_ref(py))
    }

    fn parent(&self, py: Python<'_>, id: &str) -> Option<Py<PyAny>> {
        self.spans
            .parent(id, |span| span)
            .map(|span| span.clone_ref(py))
    }

    fn finish(&mut self, id: &str, context: Py<PyAny>) -> Option<Py<PyAny>> {
        self.spans.finish(id, |_| context)
    }

    fn active_ids(&self) -> Vec<String> {
        self.spans.active.keys().cloned().collect()
    }

    fn reset(&mut self) {
        self.spans = Spans::default();
    }

    fn __traverse__(&self, visit: PyVisit<'_>) -> Result<(), PyTraverseError> {
        for value in self
            .spans
            .active
            .values()
            .chain(self.spans.ended().values())
        {
            visit.call(value)?;
        }
        Ok(())
    }

    fn __clear__(&mut self) {
        self.reset();
    }
}

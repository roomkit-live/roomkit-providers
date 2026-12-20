//! Media requests on the bridge runtime.
use crate::stream::Feed;
use crate::{
    errors::Failure,
    fork::{self, Kept},
    runtime,
    stream::PythonStream,
};
use pyo3::{
    exceptions::{PyRuntimeError, PyValueError},
    prelude::*,
};
use std::pin::Pin;
use std::{sync::Arc, time::Duration};

pub(crate) type Answer<T> = Pin<Box<dyn Future<Output = Result<T, Failure>> + Send>>;
type Provider = Arc<dyn MediaVendor>;
type Builder = fn(&str, String) -> Result<Provider, String>;

pub(crate) trait MediaVendor: Send + Sync {
    fn build(config: &str, key: String) -> Result<Provider, String>
    where
        Self: Sized;
    fn name() -> &'static str
    where
        Self: Sized;
    fn create(self: Arc<Self>, request: String) -> Answer<String>;
    fn get(self: Arc<Self>, id: String) -> Answer<String>;
    fn wait(self: Arc<Self>, id: String, interval: Duration, timeout: Duration) -> Answer<String>;
    fn download(self: Arc<Self>, id: String) -> Answer<Vec<u8>>;
    fn stream(self: Arc<Self>, model: String, prompt: String, media: String) -> Feed;
}
pub(crate) struct Entry {
    name: fn() -> &'static str,
    build: Builder,
}
impl Entry {
    pub(crate) const fn of<V: MediaVendor>() -> Self {
        Self {
            name: V::name,
            build: V::build,
        }
    }
}

#[pyclass(frozen, name = "_Media", module = "roomkit_providers._native")]
pub(super) struct Media(Kept<Provider>, &'static str);
impl Media {
    fn inner(&self) -> PyResult<Provider> {
        fork::ensure_unforked()?;
        self.0
            .get()
            .cloned()
            .ok_or_else(|| PyRuntimeError::new_err("the provider was released"))
    }
}

#[pymethods]
impl Media {
    #[new]
    fn new(py: Python<'_>, vendor: &str, config: &str, key: String) -> PyResult<Self> {
        fork::ensure_unforked()?;
        let entry = crate::vendors::MEDIA_VENDORS
            .iter()
            .find(|e| (e.name)() == vendor)
            .ok_or_else(|| PyValueError::new_err("unknown media provider"))?;
        fork::mark_started();
        let media = py
            .detach(|| (entry.build)(config, key))
            .map_err(PyValueError::new_err)?;
        Ok(Self(Kept::new(media), (entry.name)()))
    }
    fn create<'py>(&self, py: Python<'py>, request: String) -> PyResult<Bound<'py, PyAny>> {
        runtime::call(py, self.1, self.inner()?.create(request))
    }
    fn get<'py>(&self, py: Python<'py>, id: String) -> PyResult<Bound<'py, PyAny>> {
        runtime::call(py, self.1, self.inner()?.get(id))
    }
    fn wait<'py>(
        &self,
        py: Python<'py>,
        id: String,
        interval: f64,
        timeout: f64,
    ) -> PyResult<Bound<'py, PyAny>> {
        let media = self.inner()?;
        let seconds = |s| {
            Duration::try_from_secs_f64(s).map_err(|_| PyValueError::new_err("invalid duration"))
        };
        let interval = seconds(interval)?;
        let timeout = seconds(timeout)?;
        runtime::call(py, self.1, media.wait(id, interval, timeout))
    }
    fn download<'py>(&self, py: Python<'py>, id: String) -> PyResult<Bound<'py, PyAny>> {
        runtime::call(py, self.1, self.inner()?.download(id))
    }
    fn stream(&self, model: String, prompt: String, media: String) -> PyResult<PythonStream> {
        let feed = self.inner()?.stream(model, prompt, media);
        Ok(PythonStream::fed(feed, self.1))
    }
}

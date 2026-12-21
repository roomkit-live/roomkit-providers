//! Shared bridge for single-frame requests with caller-owned HTTP transports.

use crate::{
    errors::{Failure, guarded},
    fork::{self, Kept},
    runtime,
    tokens::{self, PythonTokenAsks},
    vendor::key_of,
    vendors::REMOTE_VISION,
};
use pyo3::{
    exceptions::{PyRuntimeError, PyValueError},
    prelude::*,
};
use roomkit::video::{VideoFrame, VideoFrameOptions};
use roomkit_providers_client::{
    HttpTransport,
    vision::{JpegVision, frame_to_jpeg},
};
use std::sync::Arc;

pub(crate) type Backend = Arc<dyn JpegVision>;
pub(crate) type Host = Option<Arc<dyn HttpTransport>>;
pub(crate) trait RemoteVisionVendor {
    type Config: serde::de::DeserializeOwned;
    const NAME: &'static str;
    fn provider(config: Self::Config, key: String, host: Host) -> Result<Backend, Failure>;
}
impl Entry {
    pub(crate) const fn of<V: RemoteVisionVendor>() -> Self {
        Self {
            name: V::NAME,
            create: build::<V>,
        }
    }
}
fn build<V: RemoteVisionVendor>(form: &str, key: String, host: Host) -> Result<Backend, Failure> {
    let config = serde_json::from_str(form)
        .map_err(|_| Failure::refused("invalid vision configuration", V::NAME))?;
    V::provider(config, key, host)
}

pub(crate) struct Entry {
    pub(crate) name: &'static str,
    pub(crate) create: fn(&str, String, Host) -> Result<Backend, Failure>,
}

pub(crate) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_class::<Provider>()
}

#[pyclass(frozen, name = "_RemoteVision", module = "roomkit_providers._native")]
struct Provider {
    provider: Kept<Backend>,
    label: &'static str,
}

#[pymethods]
impl Provider {
    #[new]
    fn new(
        py: Python<'_>,
        vendor: &str,
        config_json: &str,
        api_key: &Bound<'_, PyAny>,
        transport: bool,
    ) -> PyResult<Self> {
        fork::ensure_unforked()?;
        let entry = REMOTE_VISION
            .iter()
            .find(|item| item.name == vendor)
            .ok_or_else(|| PyValueError::new_err("unknown remote vision provider"))?;
        guarded(py, entry.name, || {
            fork::mark_started();
            let host: Host = if transport {
                Some(Arc::new(crate::transport::PythonTransport))
            } else {
                None
            };
            let key = key_of(api_key)?.unwrap_or_default();
            let backend = (entry.create)(config_json, key, host).map_err(|e| e.raised(py))?;
            Ok(Self {
                provider: Kept::new(backend),
                label: entry.name,
            })
        })
    }

    #[pyo3(signature = (frame, prompt=None, schema=None, asks=None))]
    fn analyze<'py>(
        &self,
        py: Python<'py>,
        frame: (&[u8], String, u32, u32),
        prompt: Option<String>,
        schema: Option<&str>,
        asks: Option<Bound<'_, PythonTokenAsks>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        fork::ensure_unforked()?;
        let label = self.label;
        let provider = self
            .provider
            .get()
            .cloned()
            .ok_or_else(|| PyRuntimeError::new_err("released vision session"))?;
        let (data, codec, width, height) = frame;
        let frame = VideoFrame::new(
            data.to_vec().into(),
            VideoFrameOptions {
                codec,
                width,
                height,
                ..Default::default()
            },
        )
        .map_err(|e| PyValueError::new_err(e.to_string()))?;
        let schema = schema
            .map(serde_json::from_str)
            .transpose()
            .map_err(|_| PyValueError::new_err("invalid vision schema"))?;
        let asks = asks.map(|a| a.get().held()).transpose()?;
        runtime::call(
            py,
            label,
            tokens::asking(asks, async move {
                // Preserve the SDK's pass-through for already encoded camera payloads.
                let jpeg = if frame.is_encoded() {
                    frame.data.to_vec()
                } else {
                    frame_to_jpeg(frame)
                        .await
                        .map_err(|e| Failure::refused(&e.to_string(), label))?
                };
                let answer = provider
                    .analyze_jpeg(&jpeg, prompt.as_deref(), schema.as_ref())
                    .await?;
                let metadata = serde_json::to_string(&answer.metadata)
                    .map_err(|_| Failure::refused("invalid vision metadata", label))?;
                Ok((answer.description, metadata))
            }),
        )
    }
}

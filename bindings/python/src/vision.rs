//! Hand selected RGB frames to the same Rust provider as the native video pipeline.
use crate::vendors::VISION_VENDORS;
use crate::{
    errors::Failure,
    fork::{self, Kept},
    runtime,
};
use pyo3::{
    exceptions::{PyRuntimeError, PyValueError},
    prelude::*,
};
use roomkit::video::{VideoFrame, VideoFrameOptions, VisionProvider};
use std::sync::Arc;

pub(crate) type Backend = Arc<dyn VisionProvider>;

pub(crate) trait VisionVendor {
    const NAME: &'static str;
    const LABEL: &'static str;
    fn create() -> Backend;
}

pub(crate) struct VisionEntry {
    name: &'static str,
    label: &'static str,
    create: fn() -> Backend,
}

impl VisionEntry {
    pub(crate) const fn of<V: VisionVendor>() -> Self {
        Self {
            name: V::NAME,
            label: V::LABEL,
            create: V::create,
        }
    }
}

pub(super) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let names: Vec<_> = VISION_VENDORS
        .iter()
        .map(|entry| entry.name)
        .chain(crate::vendors::REMOTE_VISION.iter().map(|entry| entry.name))
        .collect();
    module.add("_vision_vendors", names)?;
    module.add_class::<Provider>()
}

#[pyclass(frozen, name = "_VisionProvider", module = "roomkit_providers._native")]
struct Provider {
    provider: Kept<Backend>,
    label: &'static str,
}

impl Provider {
    fn provider(&self) -> PyResult<Backend> {
        fork::ensure_unforked()?;
        self.provider
            .get()
            .cloned()
            .ok_or_else(|| PyRuntimeError::new_err("released vision session"))
    }
}

#[pymethods]
impl Provider {
    #[new]
    fn new(vendor: &str) -> PyResult<Self> {
        fork::ensure_unforked()?;
        let entry = VISION_VENDORS
            .iter()
            .find(|entry| entry.name == vendor)
            .ok_or_else(|| PyValueError::new_err("unknown vision provider"))?;
        fork::mark_started();
        Ok(Self {
            provider: Kept::new((entry.create)()),
            label: entry.label,
        })
    }

    fn warmup<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let provider = self.provider()?;
        let label = self.label;
        runtime::call(py, label, async move {
            provider
                .warmup()
                .await
                .map_err(|e| Failure::refused(&e.to_string(), label))
        })
    }
    fn analyze<'py>(
        &self,
        py: Python<'py>,
        data: &[u8],
        codec: String,
        width: u32,
        height: u32,
        sequence: u64,
    ) -> PyResult<Bound<'py, PyAny>> {
        let provider = self.provider()?;
        let frame = VideoFrame::new(
            data.to_vec().into(),
            VideoFrameOptions {
                width,
                height,
                sequence,
                codec,
                ..Default::default()
            },
        )
        .map_err(|e| PyValueError::new_err(e.to_string()))?;
        let label = self.label;
        runtime::call(py, label, async move {
            let view = provider
                .analyze_frame(&frame, None, None)
                .await
                .map_err(|e| Failure::refused(&e.to_string(), label))?;
            let metadata = serde_json::to_string(&view.metadata)
                .map_err(|e| Failure::refused(&e.to_string(), label))?;
            Ok((view.description, metadata))
        })
    }
    fn close<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let provider = self.provider()?;
        let label = self.label;
        runtime::call(py, label, async move {
            provider
                .close()
                .await
                .map_err(|e| Failure::refused(&e.to_string(), label))
        })
    }
}

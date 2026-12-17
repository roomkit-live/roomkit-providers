//! Hand selected RGB frames to the same Rust provider as the native video pipeline.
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
use roomkit_providers_apple_vision::AppleVisionOcr;
use std::sync::Arc;

const LABEL: &str = "Apple Vision";
#[pyclass(frozen, module = "roomkit_providers._native")]
pub(super) struct AppleVision(Kept<Arc<AppleVisionOcr>>);
impl AppleVision {
    fn provider(&self) -> PyResult<Arc<AppleVisionOcr>> {
        fork::ensure_unforked()?;
        self.0
            .get()
            .cloned()
            .ok_or_else(|| PyRuntimeError::new_err("released OCR session"))
    }
}
#[pymethods]
impl AppleVision {
    #[new]
    fn new() -> PyResult<Self> {
        fork::ensure_unforked()?;
        fork::mark_started();
        Ok(Self(Kept::new(Arc::new(AppleVisionOcr::new()))))
    }
    fn warmup<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let provider = self.provider()?;
        runtime::call(py, LABEL, async move {
            provider
                .warmup()
                .await
                .map_err(|e| Failure::refused(&e.to_string(), LABEL))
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
        runtime::call(py, LABEL, async move {
            let view = provider
                .analyze_frame(&frame, None, None)
                .await
                .map_err(|e| Failure::refused(&e.to_string(), LABEL))?;
            let metadata = serde_json::to_string(&view.metadata)
                .map_err(|e| Failure::refused(&e.to_string(), LABEL))?;
            Ok((view.description, metadata))
        })
    }
    fn close<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let provider = self.provider()?;
        runtime::call(py, LABEL, async move {
            provider
                .close()
                .await
                .map_err(|e| Failure::refused(&e.to_string(), LABEL))
        })
    }
}

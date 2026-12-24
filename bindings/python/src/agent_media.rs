//! Explicit, one-shot ElevenLabs agent and media requests.
use crate::{errors::Failure, fork, runtime};
use pyo3::{exceptions::PyValueError, prelude::*};
use roomkit_providers_elevenlabs::{ElevenLabsConfig, ElevenLabsOperation, ElevenLabsTtsProvider};

#[pyfunction]
pub(super) fn agent_media<'py>(
    py: Python<'py>,
    key: String,
    request: &str,
) -> PyResult<Bound<'py, PyAny>> {
    const LABEL: &str = "ElevenLabs";
    fork::ensure_unforked()?;
    let op: ElevenLabsOperation = serde_json::from_str(request)
        .map_err(|_| PyValueError::new_err("invalid ElevenLabs operation"))?;
    let provider = ElevenLabsTtsProvider::new(ElevenLabsConfig::new(key))
        .map_err(|e| PyValueError::new_err(e.to_string()))?;
    fork::mark_started();
    runtime::call(py, LABEL, async move {
        provider
            .execute(op)
            .await
            .map(|v| v.to_string())
            .map_err(|e| Failure::operation(&e.to_string(), LABEL))
    })
}

//! The Python setup command uses the catalogue and installer of the Rust CLI.
use crate::{fork, runtime};
use pyo3::{
    exceptions::{PyRuntimeError, PyValueError},
    prelude::*,
};
use roomkit_providers_local_models as models;
use std::{path::PathBuf, sync::mpsc};

pub(super) fn install(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(_local_models, module)?)?;
    module.add_function(wrap_pyfunction!(_download_local_model, module)?)
}

#[pyfunction]
fn _local_models() -> PyResult<String> {
    fork::ensure_unforked()?;
    let all = models::list_local_models(None).map_err(|e| PyValueError::new_err(e.to_string()))?;
    serde_json::to_string(&(models::KINDS, all)).map_err(|e| PyValueError::new_err(e.to_string()))
}

/// The setup API is blocking. Let other Python threads run during the download.
/// Reuse the bridge's fork and shutdown handling, including cancellation on exit.
#[pyfunction]
fn _download_local_model(py: Python<'_>, name: &str, root: PathBuf) -> PyResult<PathBuf> {
    fork::ensure_unforked()?;
    let model =
        models::find_local_model(name, None).map_err(|e| PyValueError::new_err(e.to_string()))?;
    let (sender, receiver) = mpsc::channel();
    runtime::spawn(async move {
        let result = models::download_local_model(model, Some(&root)).await;
        drop(sender.send(result));
    })?;
    py.detach(move || receiver.recv())
        .map_err(|_| PyRuntimeError::new_err("model download interrupted"))?
        .map_err(|e| PyRuntimeError::new_err(e.to_string()))
}

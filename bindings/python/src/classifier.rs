//! One asynchronous bridge for RoomKit's typed decision providers.
use crate::{
    errors::{self, Failure},
    fork::{self, Kept},
    runtime,
};
use pyo3::{
    exceptions::{PyRuntimeError, PyValueError},
    prelude::*,
};
use roomkit_ai::classifiers::{Answers, Classifier, ClassifierFuture, Questions, SharedState};
use roomkit_providers_client::decisions::{Api, DecisionClassifier};
use serde_json::Value;
use std::{sync::Arc, time::Duration};

pub(crate) trait Backend: Classifier {
    fn start(&self) -> ClassifierFuture<'_, ()> {
        Box::pin(async { Err("this classifier has no managed server".into()) })
    }

    fn content<'a>(
        &'a self,
        _input: &'a [Value],
        _questions: &'a Questions,
    ) -> ClassifierFuture<'a, Answers> {
        Box::pin(async { Err("this classifier requires text or structured state".into()) })
    }
}

impl<A: Api> Backend for DecisionClassifier<A> {
    fn content<'a>(
        &'a self,
        input: &'a [Value],
        questions: &'a Questions,
    ) -> ClassifierFuture<'a, Answers> {
        Box::pin(async move { Ok(self.classify_content(input, questions).await?) })
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct Config {
    pub(crate) model: Option<String>,
    pub(crate) base_url: Option<String>,
}

pub(crate) trait ClassifierVendor {
    const NAME: &'static str;
    fn build(
        config: &str,
        key: Option<String>,
        timeout: Duration,
    ) -> Result<Arc<dyn Backend>, String>;
}

type Build = fn(&str, Option<String>, Duration) -> Result<Arc<dyn Backend>, String>;

pub(crate) struct Entry {
    name: &'static str,
    build: Build,
}

impl Entry {
    pub(crate) const fn of<V: ClassifierVendor>() -> Self {
        Self {
            name: V::NAME,
            build: V::build,
        }
    }
}

#[pyclass(frozen, name = "_Classifier", module = "roomkit_providers._native")]
pub(super) struct PythonClassifier(Kept<Arc<dyn Backend>>, &'static str);

impl PythonClassifier {
    fn backend(&self) -> PyResult<Arc<dyn Backend>> {
        fork::ensure_unforked()?;
        self.0
            .get()
            .cloned()
            .ok_or_else(|| PyRuntimeError::new_err("the classifier was released"))
    }
}

#[pymethods]
impl PythonClassifier {
    #[new]
    fn new(
        py: Python<'_>,
        vendor: &str,
        config: &str,
        api_key: &Bound<'_, PyAny>,
        timeout: f64,
    ) -> PyResult<Self> {
        fork::ensure_unforked()?;
        let entry = crate::vendors::CLASSIFIERS
            .iter()
            .find(|entry| entry.name == vendor)
            .ok_or_else(|| PyValueError::new_err("unknown decision provider"))?;
        let timeout = Duration::try_from_secs_f64(timeout)
            .ok()
            .filter(|d| !d.is_zero())
            .ok_or_else(|| PyValueError::new_err("timeout must be positive and finite"))?;
        let key = crate::vendor::key_of(api_key)?;
        errors::guarded(py, entry.name, || {
            fork::mark_started();
            let provider = py
                .detach(move || (entry.build)(config, key, timeout))
                .map_err(PyValueError::new_err)?;
            Ok(Self(Kept::new(provider), entry.name))
        })
    }

    fn classify<'py>(
        &self,
        py: Python<'py>,
        state: String,
        questions: String,
        content: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let backend = self.backend()?;
        let label = self.1;
        runtime::call(py, label, async move {
            let state: Value = serde_json::from_str(&state)
                .map_err(|_| Failure::refused("invalid decision state", label))?;
            let questions: Questions = serde_json::from_str(&questions)
                .map_err(|_| Failure::refused("invalid decision questions", label))?;
            let answers = if content {
                let input = state
                    .as_array()
                    .ok_or_else(|| Failure::refused("content must be an array", label))?;
                backend.content(input, &questions).await
            } else {
                backend.classify(&SharedState::new(state), &questions).await
            }
            .map_err(|e| Failure::refused(&e.to_string(), label))?;
            serde_json::to_string(&answers)
                .map_err(|_| Failure::refused("invalid decision answers", label))
        })
    }

    fn start<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let backend = self.backend()?;
        let label = self.1;
        runtime::call(py, label, async move {
            backend
                .start()
                .await
                .map_err(|e| Failure::refused(&e.to_string(), label))
        })
    }

    fn close<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let backend = self.backend()?;
        let label = self.1;
        runtime::call(py, label, async move {
            backend
                .close()
                .await
                .map_err(|e| Failure::refused(&e.to_string(), label))
        })
    }
}

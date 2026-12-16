//! Explicit checkpoint management, independent of chat sessions.
//! Only the latest byte counts cross to Python, on its own event loop.
use super::{
    errors::Failure,
    fork::{self, Kept},
};
use pyo3::prelude::*;
use std::{pin::Pin, sync::Arc};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

pub(crate) type Operation<T> = Pin<Box<dyn Future<Output = Result<T, Failure>> + Send>>;

/// Optional operations over the exact provider instance used for inference.
pub(crate) trait Library: Send + Sync {
    fn prepare(self: Arc<Self>) -> Operation<String>;
    fn models(self: Arc<Self>) -> Operation<String>;
    fn remove(self: Arc<Self>, id: String, revision: String) -> Operation<()>;
    fn install(
        self: Arc<Self>,
        id: String,
        revision: String,
        cancel: CancellationToken,
        bytes: watch::Sender<(u64, u64)>,
    ) -> Operation<()>;
}

#[derive(Debug)]
#[pyclass(name = "_ModelDownload", frozen, module = "roomkit_providers._native")]
pub(crate) struct Download {
    cancel: Kept<CancellationToken>,
    bytes: Kept<watch::Receiver<(u64, u64)>>,
}

#[pymethods]
impl Download {
    fn cancel(&self) -> PyResult<()> {
        fork::ensure_unforked()?;
        if let Some(token) = self.cancel.get() {
            token.cancel();
        }
        Ok(())
    }

    fn progress(&self) -> PyResult<(u64, u64)> {
        fork::ensure_unforked()?;
        Ok(self.bytes.get().map_or((0, 0), |rx| *rx.borrow()))
    }
}

impl Download {
    pub(crate) fn start(
        library: Arc<dyn Library>,
        id: String,
        revision: String,
    ) -> (Self, Operation<()>) {
        let (tx, rx) = watch::channel((0, 0));
        let cancel = CancellationToken::new();
        let work = library.install(id, revision, cancel.clone(), tx);
        (
            Self {
                cancel: Kept::new(cancel),
                bytes: Kept::new(rx),
            },
            work,
        )
    }
}

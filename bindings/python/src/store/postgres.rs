//! Drive a native Postgres store. A Python connection block crosses the
//! interpreter boundary many times, but must stay inside one Tokio task.

use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;
use roomkit::{ConversationStore, StoreError};
use roomkit_providers_postgres::{
    DedupeEventIndicesOptions, DropLegacyParentIndexOptions, InitOptions, MigrateOptions,
    PostgresStore, PostgresStoreOptions,
};
use tokio::sync::{mpsc, oneshot};

use super::{Reply, read, response, shared, write};
use crate::fork::{self, Kept};
use crate::runtime;

#[pyclass(frozen, name = "_PostgresStore", module = "roomkit_providers._native")]
pub(crate) struct PythonPostgres(Kept<PostgresStore>);

impl PythonPostgres {
    fn store(&self) -> PyResult<PostgresStore> {
        fork::ensure_unforked()?;
        self.0.get().cloned().ok_or_else(closed)
    }
}

fn closed() -> PyErr {
    PyRuntimeError::new_err("Postgres connection is closed")
}

#[pymethods]
impl PythonPostgres {
    /// Share the exact same DDL with Python callers supplying an asyncpg pool.
    #[staticmethod]
    fn schema() -> (&'static str, i32) {
        use roomkit_providers_postgres::{POSTGRES_SCHEMA, POSTGRES_SCHEMA_VERSION};
        (POSTGRES_SCHEMA, POSTGRES_SCHEMA_VERSION)
    }

    #[new]
    fn new(dsn: Option<String>) -> PyResult<Self> {
        fork::ensure_unforked()?;
        fork::mark_started();
        Ok(Self(Kept::new(PostgresStore::new(PostgresStoreOptions {
            dsn,
            ..PostgresStoreOptions::default()
        }))))
    }

    fn call<'py>(
        &self,
        py: Python<'py>,
        method: String,
        args: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let store = self.store()?;
        runtime::call(py, "PostgresStore", async move {
            Ok(execute(&store, &method, &args).await)
        })
    }

    fn connection<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let store = self.store()?;
        let (requests, reader) = mpsc::channel(1);
        let (ready, opened) = oneshot::channel();
        runtime::spawn(serve(store, reader, ready))?;
        runtime::call(py, "PostgresStore", async move {
            let (kind, message) = opened.await.unwrap_or_else(|_| disconnected());
            let connection = kind.is_empty().then(|| Connection(Kept::new(requests)));
            Ok((kind, message, connection))
        })
    }
}

async fn execute(store: &PostgresStore, method: &str, args: &str) -> Reply {
    match method {
        "init" | "migrate" | "dedupe_event_indices" | "drop_legacy_parent_index" => {
            response(maintenance(store, method, args).await)
        }
        _ => shared(store, method, args).await,
    }
}

async fn maintenance(
    store: &PostgresStore,
    method: &str,
    args: &str,
) -> Result<String, StoreError> {
    match method {
        "init" => {
            let (min_size, max_size) = read(args)?;
            store.init(InitOptions { min_size, max_size }).await?;
            write(&())
        }
        "migrate" => {
            let (dry_run, confirm) = read(args)?;
            write(&store.migrate(MigrateOptions { dry_run, confirm }).await?)
        }
        "dedupe_event_indices" => {
            let (dry_run,) = read(args)?;
            write(
                &store
                    .dedupe_event_indices(DedupeEventIndicesOptions { dry_run })
                    .await?,
            )
        }
        "drop_legacy_parent_index" => {
            let (dry_run,) = read(args)?;
            write(
                &store
                    .drop_legacy_parent_index(DropLegacyParentIndexOptions { dry_run })
                    .await?,
            )
        }
        _ => Err(StoreError::Value("Unknown maintenance operation".into())),
    }
}

struct Request {
    method: String,
    args: String,
    reply: oneshot::Sender<Reply>,
}

#[pyclass(
    frozen,
    name = "_PostgresConnection",
    module = "roomkit_providers._native"
)]
pub(crate) struct Connection(Kept<mpsc::Sender<Request>>);

fn disconnected() -> Reply {
    ("unavailable", "Postgres connection is closed".into())
}

#[pymethods]
impl Connection {
    fn call<'py>(
        &self,
        py: Python<'py>,
        method: String,
        args: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        fork::ensure_unforked()?;
        let requests = self.0.get().cloned().ok_or_else(closed)?;
        runtime::call(py, "PostgresStore", async move {
            let (reply, result) = oneshot::channel();
            let request = Request {
                method,
                args,
                reply,
            };
            if requests.send(request).await.is_err() {
                return Ok(disconnected());
            }
            Ok(result.await.unwrap_or_else(|_| disconnected()))
        })
    }
}

// A lost Python awaitable drops its receiver. Drop the query too, so the
// driver's cancellation barrier runs before another query borrows the client.
async fn serve(
    store: PostgresStore,
    mut requests: mpsc::Receiver<Request>,
    ready: oneshot::Sender<Reply>,
) {
    let mut notification = Some(ready);
    let result: Result<(), StoreError> = store
        .connection(async {
            if let Some(open) = notification.take()
                && open.send(("", "null".into())).is_err()
            {
                return Ok(());
            }
            while let Some(Request {
                method,
                args,
                mut reply,
            }) = requests.recv().await
            {
                if method == "release" {
                    notification = Some(reply);
                    break;
                }
                tokio::select! {
                    biased;
                    () = reply.closed() => {}
                    response = execute(&store, &method, &args) => { drop(reply.send(response)); }
                }
            }
            Ok(())
        })
        .await;
    // Before entry this reports an acquisition failure. After entry it
    // acknowledges release only once the driver's cleanup has completed.
    if let Some(reply) = notification {
        drop(reply.send(response(result.and_then(|()| write(&())))));
    }
}

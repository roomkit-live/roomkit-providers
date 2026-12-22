//! Pass full-text queries and document writes to the native provider.

use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;
use roomkit::{ChannelError, StoreError};
use roomkit_ai::knowledge::{IndexOptions, KnowledgeSource, SearchOptions};
use roomkit_providers_postgres::{
    InitOptions, PostgresKnowledgeSource, PostgresKnowledgeSourceOptions,
};
use serde_json::json;

use super::{read, response, write};
use crate::fork::{self, Kept};
use crate::runtime;

#[pyclass(
    frozen,
    name = "_PostgresKnowledgeSource",
    module = "roomkit_providers._native"
)]
pub(crate) struct PythonKnowledge(Kept<PostgresKnowledgeSource>);

#[pymethods]
impl PythonKnowledge {
    #[new]
    fn new(dsn: Option<String>, source_name: String, language: String) -> PyResult<Self> {
        fork::ensure_unforked()?;
        fork::mark_started();
        let options = PostgresKnowledgeSourceOptions {
            dsn,
            pool: None,
            source_name,
            language,
        };
        Ok(Self(Kept::new(PostgresKnowledgeSource::new(options))))
    }

    fn call<'py>(
        &self,
        py: Python<'py>,
        method: String,
        args: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        fork::ensure_unforked()?;
        let source = self
            .0
            .get()
            .cloned()
            .ok_or_else(|| PyRuntimeError::new_err("Postgres knowledge source is closed"))?;
        runtime::call(py, "PostgresKnowledgeSource", async move {
            Ok(response(execute(&source, &method, &args).await))
        })
    }
}

async fn execute(
    source: &PostgresKnowledgeSource,
    method: &str,
    args: &str,
) -> Result<String, StoreError> {
    match method {
        "init" => {
            let (min_size, max_size) = read(args)?;
            source.init(InitOptions { min_size, max_size }).await?;
        }
        "close" => source.close().await,
        "index" => {
            let (content, metadata): (String, _) = read(args)?;
            source
                .index(&content, IndexOptions { metadata })
                .await
                .map_err(failure)?;
        }
        "search" => {
            let (query, room_id, limit): (String, _, _) = read(args)?;
            let hits = source
                .search(&query, SearchOptions { room_id, limit })
                .await
                .map_err(failure)?;
            let records: Vec<_> = hits
                .into_iter()
                .map(|hit| {
                    json!({
                        "content": hit.content,
                        "score": hit.score,
                        "source": hit.source,
                        "metadata": hit.metadata,
                    })
                })
                .collect();
            return write(&records);
        }
        _ => return Err(StoreError::Value("Unknown knowledge operation".into())),
    }
    write(&())
}

fn failure(error: ChannelError) -> StoreError {
    match error.downcast::<StoreError>() {
        Ok(error) => *error,
        Err(error) => match error.to_string().as_str() {
            "an id of a document must be a text"
            | "room_id of a document must be a text"
            | "source of a document must be a text" => {
                StoreError::Value("a document holds a value the database refuses (22000)".into())
            }
            _ => StoreError::unavailable("Postgres knowledge source unavailable"),
        },
    }
}

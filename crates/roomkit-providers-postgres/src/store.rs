//! [`PostgresStore`], the [`roomkit::ConversationStore`] over a Postgres database.

use std::fmt;
use std::future::Future;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use roomkit::StoreError;
use roomkit::model::{Metadata, RoomEvent};

use crate::error::{Failure, NoConnection};
use crate::lent::{Lent, cancellable};
use crate::options::{
    DedupeEventIndicesOptions, DropLegacyParentIndexOptions, InitOptions, MigrateOptions,
    PostgresStoreOptions,
};
use crate::spans::QuerySpans;
use crate::{pool, rows, schema};

mod conversation;
mod generation;
use generation::PoolGeneration;

/// The budget for acquisition and, separately, for release: Python's `_acquire_timeout`.
pub(crate) const ACQUIRE_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a close gives the connections in use: Python's `_close_timeout`.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(1);

/// A conversation store in a Postgres database, on the Python
/// implementation's schema (see the [crate] documentation): Python's
/// `PostgresStore`.
///
/// Every read returns copies and every write copies in (RFC §14.4). Each
/// method that writes is one statement or one transaction: a commit's event,
/// its room's counters and its target are written together or not at all
/// (RFC §14.3), even across processes. Its clones share the pool.
#[derive(Clone)]
pub struct PostgresStore {
    shared: Arc<Shared>,
}

pub(crate) struct Shared {
    dsn: Option<String>,
    pool: RwLock<Option<PoolGeneration>>,
    owns_pool: bool,
    telemetry: QuerySpans,
}

impl fmt::Debug for PostgresStore {
    /// Writes no DSN: one holds a password.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PostgresStore")
            .field("owns_pool", &self.shared.owns_pool)
            .finish_non_exhaustive()
    }
}

impl PostgresStore {
    /// The store of `options.dsn`, or of `options.pool`, which stays the
    /// integrator's: no I/O happens here. [`init`](Self::init) must run
    /// before any other operation.
    pub fn new(options: PostgresStoreOptions) -> Self {
        let PostgresStoreOptions {
            dsn,
            pool,
            cancel_query,
        } = options;
        Self {
            shared: Arc::new(Shared {
                dsn,
                owns_pool: pool.is_none(),
                pool: RwLock::new(pool.map(|pool| PoolGeneration::external(pool, cancel_query))),
                telemetry: QuerySpans::default(),
            }),
        }
    }

    /// The [`RoomEvent`] a row of the `events` table stores: Python's
    /// `event_from_row`, for a host that reads events with a query of its own
    /// and reads them as the store would. The row carries every column of
    /// `events`; columns beyond them are ignored.
    ///
    /// # Errors
    ///
    /// Fails [`StoreError::Unavailable`] for a row without those columns, or
    /// one the model refuses.
    pub fn event_from_row(row: &tokio_postgres::Row) -> Result<RoomEvent, StoreError> {
        Ok(rows::event(row)?)
    }

    /// Creates the connection pool if needed, and ensures the schema exists:
    /// Python's `init(min_size=2, max_size=10)`. It runs only additive,
    /// idempotent schema maintenance, under an advisory lock, in one
    /// transaction, so a fleet restarting at once runs it one process after
    /// the other, and a library upgrade destroys no data but, once, address rows no
    /// read serves: one whose organization holds the address, or whose identity no
    /// longer declares it (RFC §17.2).
    ///
    /// # Errors
    ///
    /// Fails [`StoreError::Unavailable`], its cause a
    /// [`PostgresSchemaError`](crate::PostgresSchemaError) for a version 1
    /// schema, which is left as it is ([`migrate`](Self::migrate) moves it),
    /// else what failed; [`StoreError::Value`] for sizes or a connection
    /// string asyncpg refuses.
    pub async fn init(&self, options: InitOptions) -> Result<(), StoreError> {
        cancellable(async {
            if self.pool().is_none() {
                let (pool, tls) = pool::open(
                    self.shared.dsn.as_deref(),
                    options.min_size,
                    options.max_size,
                )
                .await?;
                // Kept before the schema is read, as Python keeps it: a schema
                // `init` refuses is one `migrate` moves, on this pool.
                self.install_pool(PoolGeneration::owned(pool, tls));
            }
            let mut client = self.client().await?;
            Ok(schema::prepare(&mut client).await?)
        })
        .await
    }

    /// The explicit, opt-in schema migration, which never runs on its own:
    /// Python's `migrate(*, dry_run=True, confirm=False)`. Only
    /// `dry_run: false` with `confirm: true` drops a version 1 schema's
    /// tables, irreversibly; its report is Python's `dict`, with
    /// `detected_version`, `action` (`noop`, `dry_run`, `migrated`) and
    /// `dropped_tables`.
    ///
    /// # Errors
    ///
    /// Fails [`StoreError::Unavailable`], its cause a
    /// [`PostgresSchemaError`](crate::PostgresSchemaError) for a run without
    /// `confirm`, else what failed.
    pub async fn migrate(&self, options: MigrateOptions) -> Result<Metadata, StoreError> {
        cancellable(async {
            let mut client = self.client().await?;
            Ok(schema::migrate(&mut client, options.dry_run, options.confirm).await?)
        })
        .await
    }

    /// Repairs duplicate event indexes a release before could leave, then
    /// enforces their uniqueness, in one transaction: Python's
    /// `dedupe_event_indices(*, dry_run=True)`. Renumbering shifts indexes,
    /// so read markers may be off afterwards: run it in a maintenance window,
    /// on a backup first. Its report is Python's `dict`, with `action`
    /// (`dry_run`, `noop`, `repaired`), `duplicate_rows`, `affected_rooms`
    /// and `now_unique`.
    ///
    /// # Errors
    ///
    /// Fails [`StoreError::Unavailable`] when the database fails.
    pub async fn dedupe_event_indices(
        &self,
        options: DedupeEventIndicesOptions,
    ) -> Result<Metadata, StoreError> {
        cancellable(async {
            let mut client = self.client().await?;
            Ok(schema::dedupe_event_indices(&mut client, options.dry_run).await?)
        })
        .await
    }

    /// Drops the single-column `idx_events_parent` the composite index
    /// supersedes, which [`init`](Self::init) never does: Python's
    /// `drop_legacy_parent_index(*, dry_run=True)`. Its report is Python's
    /// `dict`, with `action` (`dry_run`, `noop`, `dropped`).
    ///
    /// # Errors
    ///
    /// Fails [`StoreError::Unavailable`] when the database fails.
    pub async fn drop_legacy_parent_index(
        &self,
        options: DropLegacyParentIndexOptions,
    ) -> Result<Metadata, StoreError> {
        cancellable(async {
            let mut client = self.client().await?;
            Ok(schema::drop_legacy_parent_index(&mut client, options.dry_run).await?)
        })
        .await
    }

    // Another clone can finish opening the pool during our await. Keep its
    // generation, including the TLS configuration used to cancel its queries.
    fn install_pool(&self, generation: PoolGeneration) {
        self.shared
            .pool
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert(generation);
    }

    /// The pool, if the store holds one.
    fn pool(&self) -> Option<PoolGeneration> {
        self.shared
            .pool
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// `work` under its `store.<operation>` span, Python's `_query_span`, its
    /// statement cancelled on the server if its caller cuts it. A plain function:
    /// another future around `around`'s would triple what a call holds.
    fn spanned<'a, T: 'a>(
        &'a self,
        operation: &'a str,
        table: &'a str,
        work: impl Future<Output = Result<T, StoreError>> + 'a,
    ) -> impl Future<Output = Result<T, StoreError>> + 'a {
        self.shared
            .telemetry
            .around(operation, table, cancellable(work))
    }

    /// A connection of the pool, waited for at most [`ACQUIRE_TIMEOUT`], lent to
    /// the operation running: one its caller cuts has its statement cancelled on
    /// the server, as asyncpg cancels it (HITL 3ebe4596).
    async fn client(&self) -> Result<Lent, StoreError> {
        if let Some(bound) = crate::connection::current(&self.shared) {
            return bound.client().await;
        }
        let generation = self.initialized_pool()?;
        Ok(Lent::new(generation.checkout().await?, generation.tls))
    }

    fn initialized_pool(&self) -> Result<PoolGeneration, StoreError> {
        self.pool()
            .ok_or_else(|| StoreError::unavailable(NoConnection::NotInitialized))
    }
}

/// `outcome` for a refusal Python raises once the operation's span ended, `ok`: the
/// span's failure is what else went wrong.
fn after_the_span(outcome: Result<(), Failure>) -> Result<Result<(), StoreError>, StoreError> {
    match outcome {
        Ok(()) => Ok(Ok(())),
        Err(Failure::Refused(refused)) => Ok(Err(refused)),
        Err(failure) => Err(failure.into()),
    }
}

/// `outcome` for a row the model refuses: Python decodes a read's row once its span
/// ended, `ok`.
fn decoded_after_the_span<T>(
    outcome: Result<T, Failure>,
) -> Result<Result<T, StoreError>, StoreError> {
    match outcome {
        Ok(read) => Ok(Ok(read)),
        Err(unread @ (Failure::Json(_) | Failure::OutOfRange(_))) => Ok(Err(unread.into())),
        Err(failure) => Err(failure.into()),
    }
}

impl PostgresStore {
    fn with_connection<'a, W, T, E>(
        &'a self,
        work: W,
    ) -> impl Future<Output = Result<T, E>> + Send + 'a
    where
        W: Future<Output = Result<T, E>> + Send + 'a,
        T: Send + 'a,
        E: From<StoreError> + Send + 'a,
    {
        // A nested block keeps one copy of its body, not an acquisition state
        // machine in every enclosing store operation's future.
        Box::pin(async move {
            if crate::connection::current(&self.shared).is_some() {
                return work.await;
            }
            // Validate supplied pools before acquisition, even outside a Tokio runtime.
            let scope = self.pool().map(PoolGeneration::for_scope).transpose()?;
            let runtime = tokio::runtime::Handle::try_current().map_err(StoreError::unavailable)?;
            let (generation, cancel) =
                scope.ok_or_else(|| StoreError::unavailable(NoConnection::NotInitialized))?;
            let client = generation.checkout().await?;
            crate::connection::Bound::run(Arc::clone(&self.shared), client, cancel, runtime, work)
                .await
        })
    }

    async fn close_pool(&self) {
        if !self.shared.owns_pool {
            return;
        }
        let pool = self
            .shared
            .pool
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(generation) = pool {
            pool::close_own_pool(&generation.pool, CLOSE_TIMEOUT, "PostgresStore").await;
        }
    }
}

#[cfg(test)]
mod generation_tests;

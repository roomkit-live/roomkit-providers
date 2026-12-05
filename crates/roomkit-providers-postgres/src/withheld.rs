//! A database's refusal of a value a store writes, raised without the value
//! (RFC §14.3): Python's `roomkit.store._withheld`.
//!
//! Postgres refuses a value it cannot take with an error of SQLSTATE class 22
//! (data exception, asyncpg's `DataError`), whose context can quote it: a NUL
//! in a JSON text is refused with the JSON read up to it ("JSON data, line 1:
//! ..."). A write runs its statements under [`values_withheld`], which keeps
//! the SQLSTATE alone, and the store refuses the write with Python's
//! `ValueError`, naming the record: "an event holds a value the database
//! refuses (22P05)". The driver's error is neither returned nor kept as a
//! cause.
//!
//! Python names the column too where asyncpg's client refuses an argument it
//! cannot encode (a lone surrogate in a text). The driver here encodes every
//! value the model holds, so that only the server refuses one, and Python
//! names no column for the server's refusal either.

use roomkit::StoreError;
use tokio_postgres::error::SqlState;

use crate::error::Failure;

/// The SQLSTATE class of a data exception.
const DATA_EXCEPTION: &str = "22";

/// What a write of `what` ("an event") meets, the database's refusal of one of
/// its values withheld: [`Failure::Withheld`], its SQLSTATE alone kept. Any
/// other failure passes through.
pub(crate) fn values_withheld(what: &'static str) -> impl Fn(Failure) -> Failure {
    move |failure| {
        if let Failure::Database(error) = &failure
            && let Some(code) = error.code()
            && code.code().starts_with(DATA_EXCEPTION)
        {
            return Failure::Withheld {
                what,
                code: code.clone(),
            };
        }
        failure
    }
}

/// The refusal of a write of `what` whose value the database refused with
/// `code`: Python's `ValueError`, in its words.
pub(crate) fn refusal(what: &str, code: &SqlState) -> StoreError {
    StoreError::Value(format!(
        "{what} holds a value the database refuses ({})",
        code.code()
    ))
}

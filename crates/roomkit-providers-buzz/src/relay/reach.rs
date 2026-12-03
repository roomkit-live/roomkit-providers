//! What the source reaches the relay with beside its URL: the variables
//! of the environment, read at each connection as websockets reads its
//! proxy variables; the TLS of a secure connection, made at each from what
//! the environment and the system name; and websockets' bound on the
//! connections a redirected upgrade may take. A replay sets them.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use roomkit_core::rules::python_repr;
use tokio_rustls::rustls::ClientConfig;

use crate::json::parsed_int;

/// The TLS of a secure connection, the relay's or an `https` proxy's,
/// being made.
pub(crate) type Securing = Pin<Box<dyn Future<Output = Result<Arc<ClientConfig>, String>> + Send>>;

/// The variable websockets reads its bound on redirects from, when it is
/// imported.
const MAX_REDIRECTS: &str = "WEBSOCKETS_MAX_REDIRECTS";

/// websockets' bound where the variable is not set.
const DEFAULT_MAX_REDIRECTS: i64 = 10;

/// What the source reaches the relay with.
#[derive(Clone)]
pub(crate) struct Reach {
    /// The variables of the environment, in its order.
    pub(crate) variables: Arc<dyn Fn() -> Vec<(String, String)> + Send + Sync>,
    /// The TLS of a secure connection: the relay's, and an `https`
    /// proxy's.
    pub(crate) tls: Arc<dyn Fn() -> Securing + Send + Sync>,
    /// How many connections one opening may take, each but the last
    /// redirected: websockets' `MAX_REDIRECTS`.
    pub(crate) max_redirects: i64,
}

impl Reach {
    /// What the machine gives: its environment, read at each connection,
    /// and its TLS; the bound `WEBSOCKETS_MAX_REDIRECTS` names now, as
    /// websockets reads it once.
    ///
    /// # Errors
    ///
    /// Python's words of a bound that is no integer, which websockets
    /// fails to be imported with.
    pub(crate) fn of_the_environment() -> Result<Self, String> {
        let written = std::env::var_os(MAX_REDIRECTS);
        let written = written.map(|value| value.to_string_lossy().into_owned());
        Ok(Self {
            variables: Arc::new(environment),
            tls: Arc::new(|| Box::pin(machine_tls())),
            max_redirects: max_redirects(written.as_deref())?,
        })
    }
}

impl std::fmt::Debug for Reach {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reach")
            .field("max_redirects", &self.max_redirects)
            .finish_non_exhaustive()
    }
}

/// The bound `written`, the variable's value, names, as Python's `int`
/// reads it: 10 where it is not set.
///
/// # Errors
///
/// Python's words of a value that writes no integer.
pub(crate) fn max_redirects(written: Option<&str>) -> Result<i64, String> {
    let Some(written) = written else {
        return Ok(DEFAULT_MAX_REDIRECTS);
    };
    parsed_int(written).ok_or_else(|| {
        let written = python_repr(written);
        format!("invalid literal for int() with base 10: {written}")
    })
}

/// The variables of the environment now, in its order.
pub(crate) fn environment() -> Vec<(String, String)> {
    let text = |value: std::ffi::OsString| value.to_string_lossy().into_owned();
    std::env::vars_os()
        .map(|(name, value)| (text(name), text(value)))
        .collect()
}

/// The TLS the HTTP providers check a server with: the authorities the
/// environment and the system name now.
async fn machine_tls() -> Result<Arc<ClientConfig>, String> {
    let tls = tokio::task::spawn_blocking(roomkit_providers_http::tls_config).await;
    let tls = tls.map_err(|error| error.to_string())?;
    let tls = tls.map_err(|unset| unset.reason().into_owned())?;
    Ok(Arc::new(tls))
}

#[cfg(test)]
mod tests {
    use super::max_redirects;

    #[test]
    fn the_bound_on_redirects_is_read_as_python_reads_it() {
        assert_eq!(max_redirects(None), Ok(10));
        assert_eq!(max_redirects(Some(" 2 ")), Ok(2));
        assert_eq!(max_redirects(Some("-1")), Ok(-1));
        assert_eq!(
            max_redirects(Some("ten")),
            Err("invalid literal for int() with base 10: 'ten'".to_owned())
        );
        assert_eq!(
            max_redirects(Some("")),
            Err("invalid literal for int() with base 10: ''".to_owned())
        );
    }
}

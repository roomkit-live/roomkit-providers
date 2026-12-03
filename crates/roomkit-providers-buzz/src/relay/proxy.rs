//! The proxy the relay's WebSocket goes through, as Python's websockets
//! (17, `proxy=True`) decides it and reaches it.
//!
//! The variables are read at each connection, as
//! [`roomkit_providers_client::proxy_variables`] reads them (Python's
//! `getproxies_environment`, which websockets reads them through too). From
//! there websockets' rules are its own, not those of the HTTP client that
//! posts to the bridge:
//!
//! - the proxy is the first variable set of `ws_proxy`, `socks_proxy`,
//!   `https_proxy` then `http_proxy` for `ws://`; of `wss_proxy`,
//!   `socks_proxy` then `https_proxy` for `wss://`, so that `http_proxy`
//!   serves no secure relay. `all_proxy` is not read. A `socks_proxy`
//!   written `http://` is a `socks5h://` one;
//! - `no_proxy` exempts the relay where it is `*`, or where an entry names
//!   its host, its host and port, or a suffix of either after a dot: `0.0.1`
//!   exempts `127.0.0.1`. A `*` among other entries exempts nothing;
//! - a proxy is written with its scheme (`http`, `https`, `socks4`,
//!   `socks4a`, `socks5`, `socks5h`), a host, no path, no query and no
//!   fragment, its host written in IDNA where it is no ASCII (an IRI);
//!   one that is not is a failure of the connection, in
//!   websockets' words, which repeat the variable. Here the words leave out
//!   the proxy's user information: a password stays out of the source's
//!   error;
//! - a SOCKS proxy fails, in Python's words, as websockets fails without
//!   `python-socks`, which `roomkit[buzz]` does not install;
//! - an `http` proxy is sent `CONNECT host:port`, its `Host`, the user agent
//!   and, where its URL holds credentials, a `Proxy-Authorization`; any
//!   answer of 2xx opens the tunnel. The bytes the proxy sends after the
//!   answer's head are the tunnel's, as RFC 9110 has it: websockets drops
//!   them, Rust keeps them;
//! - an `https` proxy is reached over TLS, as asyncio's
//!   `create_connection(ssl=True)` reaches it: the authorities the relay's
//!   TLS trusts, the proxy's host as the server's name. It is sent the same
//!   `CONNECT` within, and a secure relay's TLS runs within the proxy's.

use std::collections::HashMap;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tokio_rustls::rustls::pki_types::ServerName;

use super::reach::Reach;
use super::socket::{Transport, connected};
use super::uri::Target;
use super::url::{Split, idna, unquoted};
use crate::json::python_strip;

/// What websockets raises where a SOCKS proxy is named and `python-socks`
/// is not installed, as with `roomkit[buzz]`.
const SOCKS: &str = "connecting through a SOCKS proxy requires python-socks";

/// websockets' words of a proxy's answer that does not read as HTTP.
const UNREAD: &str = "did not receive a valid HTTP response from proxy";

/// The schemes of a proxy websockets reads.
const SCHEMES: [&str; 6] = ["socks5h", "socks5", "socks4a", "socks4", "https", "http"];

/// The longest line of a proxy's answer websockets reads, its CRLF among
/// its bytes, and the most header lines.
const MAX_LINE: usize = 8192;
const MAX_HEADERS: usize = 128;

/// A proxy, as websockets' `parse_proxy` reads it.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Proxy {
    pub(crate) scheme: String,
    pub(crate) host: String,
    pub(crate) port: u16,
    /// The user and the password, decoded.
    pub(crate) credentials: Option<(String, String)>,
}

/// Its user is shown, its password never.
impl std::fmt::Debug for Proxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let user = self.credentials.as_ref().map(|(user, _)| user);
        f.debug_struct("Proxy")
            .field("scheme", &self.scheme)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &user)
            .finish_non_exhaustive()
    }
}

/// The proxy the environment's `variables` name for `target`, as
/// websockets' `get_proxy` reads them: `None` where the relay is reached
/// directly.
pub(crate) fn proxy_for(target: &Target, variables: Vec<(String, String)>) -> Option<String> {
    let proxies = roomkit_providers_client::proxy_variables(variables);
    if exempted(&format!("{}:{}", target.host, target.port), &proxies) {
        return None;
    }
    let schemes: &[&str] = if target.secure {
        &["wss", "socks", "https"]
    } else {
        &["ws", "socks", "https", "http"]
    };
    schemes.iter().find_map(|scheme| {
        let proxy = proxies.get(*scheme)?;
        let socks_written_http = (*scheme == "socks")
            .then(|| proxy.strip_prefix("http://"))
            .flatten();
        Some(socks_written_http.map_or_else(|| proxy.clone(), |rest| format!("socks5h://{rest}")))
    })
}

/// Whether `no_proxy` exempts `host` (`host:port`), as Python's
/// `proxy_bypass_environment` decides.
fn exempted(host: &str, proxies: &HashMap<String, String>) -> bool {
    let Some(exempt) = proxies.get("no") else {
        return false;
    };
    if exempt == "*" {
        return true;
    }
    let host = host.to_lowercase();
    let host_only = without_port(&host);
    let entries = exempt.split(',').map(python_strip);
    entries.filter(|entry| !entry.is_empty()).any(|entry| {
        let name = entry.trim_start_matches('.').to_lowercase();
        let suffix = format!(".{name}");
        host_only == name || host == name || host_only.ends_with(&suffix) || host.ends_with(&suffix)
    })
}

/// `host` without the port its last colon writes, as Python's
/// `_splitport` takes it.
fn without_port(host: &str) -> &str {
    match host.rsplit_once(':') {
        Some((before, port)) if port.chars().all(|sign| sign.is_ascii_digit()) => before,
        _ => host,
    }
}

impl Proxy {
    /// `written` as websockets' `parse_proxy` reads it.
    ///
    /// # Errors
    ///
    /// websockets' words of a proxy it refuses, the proxy written without
    /// its user information; Python's of a port that does not read.
    pub(crate) fn read(written: &str) -> Result<Self, String> {
        let split = Split::of(written, "")?;
        let invalid = |reason: String| {
            format!(
                "{} isn't a valid proxy: {reason}",
                without_user_information(written)
            )
        };
        if !SCHEMES.contains(&split.scheme.as_str()) {
            return Err(invalid(format!("scheme {} isn't supported", split.scheme)));
        }
        let Some(host) = split.hostname() else {
            return Err(invalid("hostname isn't provided".to_owned()));
        };
        if !matches!(split.path.as_str(), "" | "/") {
            return Err(invalid("path is meaningless".to_owned()));
        }
        if !split.query.is_empty() {
            return Err(invalid("query is meaningless".to_owned()));
        }
        if !split.fragment.is_empty() {
            return Err(invalid("fragment is meaningless".to_owned()));
        }
        let default = if split.scheme == "https" { 443 } else { 80 };
        let port = split.port()?.filter(|port| *port != 0).unwrap_or(default);
        let credentials = match split.user_information() {
            None => None,
            Some((_, None)) => {
                return Err(invalid("username provided without password".to_owned()));
            }
            Some((user, Some(password))) => Some((unquoted(user)?, unquoted(password)?)),
        };
        // A proxy that is no ASCII is an IRI: its host is written in IDNA.
        let host = if written.is_ascii() {
            host
        } else {
            idna(&host)?
        };
        Ok(Self {
            scheme: split.scheme,
            host,
            port,
            credentials,
        })
    }

    /// A connection to `target` through the proxy, once it answered the
    /// `CONNECT` with a 2xx: over TLS for an `https` proxy, its TLS made as
    /// `reach` makes the relay's.
    ///
    /// # Errors
    ///
    /// websockets' words: a SOCKS proxy, the proxy not reached, its answer
    /// that does not read (`did not receive a valid HTTP response from
    /// proxy`) or that refuses (`proxy rejected connection: HTTP 407`);
    /// rustls's of an `https` proxy whose TLS fails.
    pub(crate) async fn tunnel(&self, target: &Target, reach: &Reach) -> Result<Transport, String> {
        if self.scheme.starts_with("socks") {
            return Err(SOCKS.to_owned());
        }
        let stream = connected(&self.host, self.port).await?;
        if self.scheme == "https" {
            let secured = self.secured(stream, reach).await?;
            return Ok(Box::new(self.through(secured, target).await?));
        }
        Ok(Box::new(self.through(stream, target).await?))
    }

    /// The TLS of an `https` proxy on `stream`: the authorities `reach`
    /// trusts, the proxy's host as the server's name.
    async fn secured(
        &self,
        stream: TcpStream,
        reach: &Reach,
    ) -> Result<TlsStream<TcpStream>, String> {
        let config = (reach.tls)().await?;
        let name = ServerName::try_from(self.host.clone()).map_err(|error| error.to_string())?;
        let secured = TlsConnector::from(config).connect(name, stream).await;
        secured.map_err(|error| error.to_string())
    }

    /// `stream` once the proxy answered its `CONNECT` with a 2xx.
    async fn through<S: AsyncRead + AsyncWrite + Unpin>(
        &self,
        mut stream: S,
        target: &Target,
    ) -> Result<S, String> {
        let asked = self.connect_request(target);
        let sent = async {
            stream.write_all(asked.as_bytes()).await?;
            stream.flush().await
        };
        sent.await.map_err(|_| UNREAD.to_owned())?;
        let status = answered(&mut stream).await.ok_or(UNREAD)?;
        if !(200..300).contains(&status) {
            return Err(format!("proxy rejected connection: HTTP {status}"));
        }
        Ok(stream)
    }

    /// websockets' `CONNECT`: the target's host and port, its `Host`, the
    /// user agent, and the proxy's credentials where it has some.
    fn connect_request(&self, target: &Target) -> String {
        let authorization =
            self.credentials
                .as_ref()
                .map_or_else(String::new, |(user, password)| {
                    let basic = STANDARD.encode(format!("{user}:{password}"));
                    format!("Proxy-Authorization: Basic {basic}\r\n")
                });
        format!(
            "CONNECT {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: {}\r\n{authorization}\r\n",
            target.host_written(true),
            target.host_written(false),
            roomkit_providers_client::USER_AGENT
        )
    }
}

/// `written` without its user information, as RoomKit's Python words a
/// proxy it refuses: unchanged where it holds no `@`; else what follows
/// its last `@`, after the scheme and its `://` where what precedes the
/// first `://` before that `@` is a scheme. Read on the text as written,
/// whatever form the proxy has (no `//`, a `/`, `?`, `#` or `://` in the
/// password), so that no part of a password stays.
fn without_user_information(written: &str) -> String {
    let Some((before, after)) = written.rsplit_once('@') else {
        return written.to_owned();
    };
    match before.split_once("://") {
        Some((scheme, _)) if is_a_scheme(scheme) => format!("{scheme}://{after}"),
        _ => after.to_owned(),
    }
}

/// Whether `text` is a URI scheme (RFC 3986): a letter, then letters,
/// digits, `+`, `.` or `-`.
fn is_a_scheme(text: &str) -> bool {
    let mut bytes = text.bytes();
    bytes
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic())
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || b"+.-".contains(&byte))
}

/// The status of a proxy's answer, as websockets reads it: a status line
/// `HTTP/1.1` or `HTTP/1.0`, a status of 100 to 599, header lines that
/// read, each line ended by CRLF; `None` for an answer that does not read
/// or does not come whole. Its head alone is read, a byte at a time, so
/// that nothing past it is taken from the tunnel.
async fn answered<S: AsyncRead + Unpin>(stream: &mut S) -> Option<u16> {
    let mut lines = Vec::new();
    loop {
        let line = line_of(stream).await?;
        if line.is_empty() {
            break;
        }
        lines.push(line);
        if lines.len() > MAX_HEADERS + 1 {
            return None;
        }
    }
    let (status_line, headers) = lines.split_first()?;
    if !headers.iter().all(|header| header_reads(header)) {
        return None;
    }
    status_of(status_line)
}

/// One line, without its CRLF, as websockets reads it: to its first LF,
/// of `MAX_LINE` bytes at most with its CRLF; `None` for a longer one, one
/// whose LF has no CR before it, or one the connection ends first.
async fn line_of<S: AsyncRead + Unpin>(stream: &mut S) -> Option<Vec<u8>> {
    let mut line = Vec::new();
    loop {
        let byte = stream.read_u8().await.ok()?;
        line.push(byte);
        if line.len() > MAX_LINE {
            return None;
        }
        if byte == b'\n' {
            break;
        }
    }
    line.strip_suffix(b"\r\n").map(<[u8]>::to_vec)
}

/// Whether `byte` may stand in a header's value or a reason phrase.
const fn of_a_value(byte: u8) -> bool {
    matches!(byte, b'\t' | 0x20..=0x7e | 0x80..=0xff)
}

/// The status a status line names, where it reads.
fn status_of(line: &[u8]) -> Option<u16> {
    let mut parts = line.splitn(3, |byte| *byte == b' ');
    let (protocol, status, reason) = (parts.next()?, parts.next()?, parts.next()?);
    if !matches!(protocol, b"HTTP/1.1" | b"HTTP/1.0") || !reason.iter().all(|b| of_a_value(*b)) {
        return None;
    }
    if status.is_empty() || !status.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let status: u16 = std::str::from_utf8(status).ok()?.parse().ok()?;
    (100..600).contains(&status).then_some(status)
}

/// Whether a header line reads: a token, a colon, a value.
fn header_reads(line: &[u8]) -> bool {
    let mut parts = line.splitn(2, |byte| *byte == b':');
    let (Some(name), Some(value)) = (parts.next(), parts.next()) else {
        return false;
    };
    let of_a_token = |byte: &u8| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(byte);
    !name.is_empty() && name.iter().all(of_a_token) && value.iter().all(|byte| of_a_value(*byte))
}

#[cfg(test)]
mod tests;

//! The relay's WebSocket opened as Python's `websockets.connect` opens it:
//! a TCP connection to each address of the host in turn, or a tunnel
//! through the proxy the environment names ([`proxy`](super::proxy)), the
//! relay's TLS within the proxy's where the proxy is reached over TLS; the
//! upgrade, a redirect followed to the next connection (300, 301, 302, 303,
//! 307 and 308 with a `Location`), as many as websockets' bound allows; all
//! within 10 seconds; a refusal worded as it raises it.

use std::net::SocketAddr;
use std::time::Duration;

use reqwest::header::{AUTHORIZATION, HeaderValue, LOCATION, USER_AGENT};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{Error, http};
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream, client_async_tls_with_config};

use super::proxy::{Proxy, proxy_for};
use super::reach::Reach;
use super::uri::{REDIRECTS, Target, redirected};

/// The relay's WebSocket.
pub(crate) type Socket = WebSocketStream<MaybeTlsStream<Transport>>;

/// What the relay's WebSocket runs on: a TCP connection, to the relay or
/// to a plain proxy, or the TLS of an `https` proxy.
pub(crate) type Transport = Box<dyn Carrier>;

/// A connection a WebSocket can run on.
pub(crate) trait Carrier: AsyncRead + AsyncWrite + Unpin + Send {}

impl<T: AsyncRead + AsyncWrite + Unpin + Send> Carrier for T {}

/// How long the connections and the upgrades may take, the redirects
/// followed among them: websockets' `open_timeout`.
const OPEN_TIMEOUT: Duration = Duration::from_secs(10);

/// The largest message read: buzzkit's `max_size`, 1 MiB.
const MAX_MESSAGE: usize = 1 << 20;

/// Opens the WebSocket at `url`, reached as `reach` says.
///
/// # Errors
///
/// What `websockets.connect` raises, in its words: an address refused, an
/// upgrade refused (`server rejected WebSocket connection: HTTP 403`), a
/// redirect not followed, too many redirects (`more than 10 redirects`), a
/// proxy that refuses or does not read, an opening that outlasted its
/// timeout.
pub(crate) async fn dial(url: &str, reach: &Reach) -> Result<Socket, String> {
    let opened = tokio::time::timeout(OPEN_TIMEOUT, followed(url, reach)).await;
    opened.unwrap_or_else(|_| Err("timed out during opening handshake".to_owned()))
}

/// The WebSocket at `url`, each redirect followed: at most as many
/// connections as websockets' bound, then a failure.
async fn followed(url: &str, reach: &Reach) -> Result<Socket, String> {
    let mut uri = url.to_owned();
    let mut target = Target::read(&uri)?;
    for _ in 0..reach.max_redirects.max(0) {
        let stream = reached(&target, reach).await?;
        match upgraded(stream, &target, reach).await? {
            Upgrade::Opened(socket) => return Ok(*socket),
            Upgrade::Redirected(location) => {
                (uri, target) = redirected(&uri, &target, &location)?;
            }
        }
    }
    Err(format!("more than {} redirects", reach.max_redirects))
}

/// A connection that leads to `target`: a tunnel through the proxy the
/// environment names for it, else a TCP connection of its own.
async fn reached(target: &Target, reach: &Reach) -> Result<Transport, String> {
    match proxy_for(target, (reach.variables)()) {
        Some(proxy) => Proxy::read(&proxy)?.tunnel(target, reach).await,
        None => Ok(Box::new(connected(&target.host, target.port).await?)),
    }
}

/// What an upgrade gave.
enum Upgrade {
    Opened(Box<Socket>),
    /// A redirect to this location.
    Redirected(String),
}

/// The upgrade asked of `target` on `stream`, over TLS for a secure one.
async fn upgraded(stream: Transport, target: &Target, reach: &Reach) -> Result<Upgrade, String> {
    let mut request = target
        .url()
        .into_client_request()
        .map_err(|error| error.to_string())?;
    let user_agent = HeaderValue::from_static(roomkit_providers_client::USER_AGENT);
    request.headers_mut().insert(USER_AGENT, user_agent);
    // websockets builds its request once connected: a user it refuses
    // fails the connection before a byte of the upgrade is sent.
    if let Some(authorization) = target.authorization()? {
        let mut authorization = HeaderValue::from_str(&authorization).map_err(|e| e.to_string())?;
        authorization.set_sensitive(true);
        request.headers_mut().insert(AUTHORIZATION, authorization);
    }
    let connector = if target.secure {
        Connector::Rustls((reach.tls)().await?)
    } else {
        Connector::Plain
    };
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE));
    let opened = client_async_tls_with_config(request, stream, Some(config), Some(connector)).await;
    match opened {
        Ok((socket, _)) => Ok(Upgrade::Opened(Box::new(socket))),
        Err(Error::Http(response)) => location_of(&response)
            .map(Upgrade::Redirected)
            .ok_or_else(|| status_refused(&response)),
        Err(error) => Err(error.to_string()),
    }
}

/// Where an answer redirects: its `Location`, for a status websockets
/// follows.
fn location_of(response: &http::Response<Option<Vec<u8>>>) -> Option<String> {
    if !REDIRECTS.contains(&response.status().as_u16()) {
        return None;
    }
    let location = response.headers().get(LOCATION)?;
    Some(String::from_utf8_lossy(location.as_bytes()).into_owned())
}

/// A TCP connection to `host`, each of its addresses tried in turn, as
/// asyncio's `create_connection` tries them.
pub(crate) async fn connected(host: &str, port: u16) -> Result<TcpStream, String> {
    let addresses = tokio::net::lookup_host((host, port)).await;
    let addresses: Vec<SocketAddr> = addresses.map_err(|error| unresolved(&error))?.collect();
    let mut refusals = Vec::new();
    for address in addresses {
        match TcpStream::connect(address).await {
            Ok(stream) => {
                // Each frame is sent at once, as asyncio sends it: a small
                // frame held back for an acknowledgement would wait for
                // the relay's delayed one.
                drop(stream.set_nodelay(true));
                return Ok(stream);
            }
            Err(error) => refusals.push(refused(&error, address)),
        }
    }
    // One refusal, or several that say the same, is raised as it is;
    // several that differ are joined.
    let first = refusals.first().cloned().unwrap_or_default();
    if refusals.iter().all(|refusal| *refusal == first) {
        return Err(first);
    }
    Err(format!("Multiple exceptions: {}", refusals.join(", ")))
}

/// asyncio's words of a connection to `address` refused: `[Errno <n>]
/// Connect call failed (<address>)`, the address as Python writes its
/// tuple.
fn refused(error: &std::io::Error, address: SocketAddr) -> String {
    let tuple = match address {
        SocketAddr::V4(address) => format!("('{}', {})", address.ip(), address.port()),
        SocketAddr::V6(address) => format!(
            "('{}', {}, {}, {})",
            address.ip(),
            address.port(),
            address.flowinfo(),
            address.scope_id()
        ),
    };
    match error.raw_os_error() {
        Some(code) => format!("[Errno {code}] Connect call failed {tuple}"),
        None => format!("{error}"),
    }
}

/// The words of a host name that does not resolve, as Python's
/// `socket.gaierror` writes them where it knows the error's number.
fn unresolved(error: &std::io::Error) -> String {
    let said = error.to_string();
    let reason = said
        .strip_prefix("failed to lookup address information: ")
        .unwrap_or(&said);
    let code = match reason {
        "Name or service not known" => Some(-2),
        "Temporary failure in name resolution" => Some(-3),
        "No address associated with hostname" => Some(-5),
        _ => None,
    };
    code.map_or_else(
        || reason.to_owned(),
        |code| format!("[Errno {code}] {reason}"),
    )
}

/// websockets' words of an upgrade refused.
fn status_refused(response: &http::Response<Option<Vec<u8>>>) -> String {
    format!(
        "server rejected WebSocket connection: HTTP {}",
        response.status().as_u16()
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use tokio::io::AsyncReadExt as _;
    use tokio::net::TcpListener;

    use super::{Reach, Target, connected, upgraded};

    #[tokio::test]
    async fn each_frame_is_sent_at_once() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let stream = connected("127.0.0.1", port).await.unwrap();
        assert!(stream.nodelay().unwrap());
    }

    // websockets asserts, once connected, that a relay URL's user holds no
    // colon (RFC 7617): the connection fails in the source's words, and
    // not a byte of the upgrade is sent.
    #[tokio::test]
    async fn a_user_with_a_colon_fails_the_upgrade_unsent() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let target = Target::read(&format!("ws://us%3Aer:pass@127.0.0.1:{port}/")).unwrap();
        let reach = Reach {
            variables: Arc::new(Vec::new),
            tls: Arc::new(|| Box::pin(async { Err("no TLS here".to_owned()) })),
            max_redirects: 10,
        };
        let stream = connected("127.0.0.1", port).await.unwrap();
        let failed = upgraded(Box::new(stream), &target, &reach);
        let failed = tokio::time::timeout(Duration::from_secs(5), failed).await;
        let failed = failed.expect("the upgrade was sent and awaits its answer");
        assert_eq!(failed.err().as_deref(), Some("AssertionError"));
        let (mut accepted, _) = listener.accept().await.unwrap();
        let mut sent = Vec::new();
        accepted.read_to_end(&mut sent).await.unwrap();
        assert!(sent.is_empty(), "{}", String::from_utf8_lossy(&sent));
    }
}

//! websockets' proxy rules where no captured case reaches them: the
//! variable a secure relay reads, a SOCKS proxy named another way, the
//! words of a proxy refused, the `CONNECT` it is sent, the answers that
//! read.

use std::time::Duration;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

use super::{Proxy, answered, proxy_for};
use crate::relay::uri::Target;

fn variables(named: &[(&str, &str)]) -> Vec<(String, String)> {
    let pair = |(name, value): &(&str, &str)| ((*name).to_owned(), (*value).to_owned());
    named.iter().map(pair).collect()
}

#[test]
fn a_secure_relay_reads_its_own_variables() {
    let secure = Target::read("wss://relay.example/").unwrap();
    let named = [
        ("wss_proxy", "http://wss.invalid:1"),
        ("https_proxy", "http://https.invalid:2"),
    ];
    let proxy = proxy_for(&secure, variables(&named));
    assert_eq!(proxy.as_deref(), Some("http://wss.invalid:1"));
    let only_http = proxy_for(&secure, variables(&[("http_proxy", "http://h.invalid:3")]));
    assert_eq!(only_http, None);
    let socks = proxy_for(&secure, variables(&[("socks_proxy", "http://s.invalid:4")]));
    assert_eq!(socks.as_deref(), Some("socks5h://s.invalid:4"));
}

#[test]
fn no_proxy_is_read_as_urllib_reads_it() {
    let target = Target::read("ws://Relay.Example:8080/").unwrap();
    let exempted = |entry: &str| {
        let named = [("http_proxy", "http://p.invalid:1"), ("no_proxy", entry)];
        proxy_for(&target, variables(&named)).is_none()
    };
    assert!(exempted("relay.example"));
    assert!(exempted(" .EXAMPLE "));
    assert!(exempted("relay.example:8080"));
    assert!(!exempted("relay.example:80"));
    assert!(!exempted("elay.example"));
    assert!(!exempted(" *"));
}

#[test]
fn a_proxy_refused_is_worded_without_its_credentials() {
    let refused = |written: &str| Proxy::read(written).unwrap_err();
    assert_eq!(
        refused("http://user:secret@proxy.invalid:1/path"),
        "http://proxy.invalid:1/path isn't a valid proxy: path is meaningless"
    );
    assert_eq!(
        refused("ftp://proxy.invalid"),
        "ftp://proxy.invalid isn't a valid proxy: scheme ftp isn't supported"
    );
    assert_eq!(
        refused("http://:1"),
        "http://:1 isn't a valid proxy: hostname isn't provided"
    );
    assert_eq!(
        refused("http://p.invalid?x"),
        "http://p.invalid?x isn't a valid proxy: query is meaningless"
    );
    let proxy = Proxy::read("HTTP://P.Invalid:0").unwrap();
    assert_eq!((proxy.host.as_str(), proxy.port), ("p.invalid", 80));
}

// The words leave out what precedes the last `@`, the scheme kept where
// a `://` precedes it, whatever the proxy's form: one with no `//`, or
// one whose user information holds a sign the split drops.
#[test]
fn no_form_of_a_proxy_puts_its_credentials_in_the_words() {
    let refused = |written: &str| Proxy::read(written).unwrap_err();
    assert_eq!(
        refused("user:secret@proxy.corp:3128"),
        "proxy.corp:3128 isn't a valid proxy: scheme user isn't supported"
    );
    assert_eq!(
        refused("http:user:secret@proxy.invalid"),
        "proxy.invalid isn't a valid proxy: hostname isn't provided"
    );
    assert_eq!(
        refused("http://user:sec\tret@proxy.invalid:1/path"),
        "http://proxy.invalid:1/path isn't a valid proxy: path is meaningless"
    );
    assert_eq!(
        refused("http://user:pw@h:1/p"),
        "http://h:1/p isn't a valid proxy: path is meaningless"
    );
    assert_eq!(
        refused("http://user:sec\r\nret@proxy.invalid:1/path"),
        "http://proxy.invalid:1/path isn't a valid proxy: path is meaningless"
    );
}

// The scheme is kept only where what precedes the first `://` is one
// (RFC 3986: a letter, then letters, digits, `+`, `.` or `-`), whatever
// the password holds unencoded: a `/`, a `?`, a `#`, a `://`.
#[test]
fn only_a_scheme_is_kept_before_the_proxy_s_host() {
    let refused = |written: &str| Proxy::read(written).unwrap_err();
    for (written, words) in [
        (
            "http://user:se/s3cret@proxy.local:3128",
            "http://proxy.local:3128 isn't a valid proxy: path is meaningless",
        ),
        (
            "http://user:se?cret@proxy.local:3128",
            "http://proxy.local:3128 isn't a valid proxy: query is meaningless",
        ),
        (
            "http://user:se#cret@proxy.local:3128",
            "http://proxy.local:3128 isn't a valid proxy: fragment is meaningless",
        ),
        (
            "user:a://b@host",
            "host isn't a valid proxy: scheme user isn't supported",
        ),
        (
            "1http://u:p@h/x",
            "h/x isn't a valid proxy: scheme  isn't supported",
        ),
        (
            "://u:p@h/x",
            "h/x isn't a valid proxy: scheme  isn't supported",
        ),
    ] {
        assert_eq!(refused(written), words, "{written}");
    }
}

// Written with no host, what stands where the host would can be a user
// and a password: the words write `***` for it, as Python's
// `without_unread_user_information` does (RMK-2391), and keep an address.
// A password cut after a head that reads as a port reads as a port then a
// path, which an address with a port and a path cannot be told from: both
// are written `***`. A port then a lone `/` can only be an address: kept.
// The `:` of an IPv6 address in brackets are no port's: kept, but with a
// port.
#[test]
fn a_proxy_with_no_host_puts_no_password_in_the_words() {
    let refused = |written: &str| Proxy::read(written).unwrap_err();
    for (written, words) in [
        (
            "http://user:se/s3cret",
            "http://*** isn't a valid proxy: path is meaningless",
        ),
        (
            "http://user:s3cret?x",
            "http://*** isn't a valid proxy: query is meaningless",
        ),
        (
            "http://:s3cret",
            "http://*** isn't a valid proxy: hostname isn't provided",
        ),
        (
            "user:s3cret",
            "*** isn't a valid proxy: scheme user isn't supported",
        ),
        (
            "user:s3cret://x",
            "*** isn't a valid proxy: scheme user isn't supported",
        ),
        (
            "user:12/s3cret",
            "*** isn't a valid proxy: scheme user isn't supported",
        ),
        (
            "user:12?s3cret",
            "*** isn't a valid proxy: scheme user isn't supported",
        ),
        (
            "proxy.local:3128",
            "proxy.local:3128 isn't a valid proxy: scheme proxy.local isn't supported",
        ),
        (
            "http://user:12/s3cret",
            "http://*** isn't a valid proxy: path is meaningless",
        ),
        (
            "http://user:/s3cret",
            "http://*** isn't a valid proxy: path is meaningless",
        ),
        (
            "http://user:12?s3cret",
            "http://*** isn't a valid proxy: query is meaningless",
        ),
        (
            "http://:12/s3cret",
            "http://*** isn't a valid proxy: hostname isn't provided",
        ),
        (
            "wss://user:12/s3cret#f",
            "wss://*** isn't a valid proxy: scheme wss isn't supported",
        ),
        (
            "http://127.0.0.1:8080/path",
            "http://*** isn't a valid proxy: path is meaningless",
        ),
        (
            "http://proxy.local/path",
            "http://proxy.local/path isn't a valid proxy: path is meaningless",
        ),
        (
            "ftp://proxy.local:8080/",
            "ftp://proxy.local:8080/ isn't a valid proxy: scheme ftp isn't supported",
        ),
        (
            "http://[::1]/x",
            "http://[::1]/x isn't a valid proxy: path is meaningless",
        ),
        (
            "http://[::1]:8080/x",
            "http://*** isn't a valid proxy: path is meaningless",
        ),
    ] {
        assert_eq!(refused(written), words, "{written}");
    }
}

#[test]
fn no_debug_form_shows_the_proxy_s_password() {
    let proxy = Proxy::read("http://user:s%65cret@p.invalid:1").unwrap();
    let shown = format!("{proxy:?}");
    assert!(
        !shown.contains("secret") && !shown.contains("s%65cret"),
        "{shown}"
    );
    assert!(
        shown.contains("p.invalid") && shown.contains("user"),
        "{shown}"
    );
}

#[test]
fn the_connect_names_the_target_and_the_credentials() {
    let proxy = Proxy::read("http://us%40er:p%3Ass@p.invalid:3128").unwrap();
    let target = Target::read("wss://[::1]/relay").unwrap();
    let request = proxy.connect_request(&target);
    let expected = format!(
        "CONNECT [::1]:443 HTTP/1.1\r\nHost: [::1]\r\nUser-Agent: {}\r\n\
         Proxy-Authorization: Basic dXNAZXI6cDpzcw==\r\n\r\n",
        roomkit_providers_client::USER_AGENT
    );
    assert_eq!(request, expected);
}

/// A proxy that writes `answer` on the connection it accepts, then closes
/// it, or keeps it open where `kept_open`.
async fn proxy_answering(answer: Vec<u8>, kept_open: bool) -> TcpStream {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        drop(socket.write_all(&answer).await);
        if kept_open {
            std::future::pending::<()>().await;
        }
        drop(socket);
    });
    TcpStream::connect(address).await.unwrap()
}

/// What `answered` reads of `answer`: it must not wait for more than the
/// proxy sent, the connection kept open or not.
async fn read_of(answer: Vec<u8>, kept_open: bool) -> Option<u16> {
    let mut stream = proxy_answering(answer.clone(), kept_open).await;
    let read = tokio::time::timeout(Duration::from_secs(5), answered(&mut stream)).await;
    let shown = String::from_utf8_lossy(&answer[..answer.len().min(40)]).into_owned();
    read.unwrap_or_else(|_| panic!("{shown:?}: the answer is still awaited"))
}

/// A status line of `total` bytes, its CRLF among them, then the head's
/// end.
fn status_line_of(total: usize) -> Vec<u8> {
    let mut line = b"HTTP/1.1 200 ".to_vec();
    line.resize(total - 2, b'x');
    line.extend(b"\r\n\r\n");
    line
}

/// An answer of 200 with `count` header lines.
fn headers_of(count: usize) -> Vec<u8> {
    let mut answer = b"HTTP/1.1 200 OK\r\n".to_vec();
    answer.extend(b"A: b\r\n".repeat(count));
    answer.extend(b"\r\n");
    answer
}

#[tokio::test]
async fn an_answer_is_read_as_websockets_reads_a_proxy_s() {
    let cases: [(&[u8], Option<u16>); 10] = [
        (b"HTTP/1.1 200 Connection established\r\n\r\n", Some(200)),
        (b"HTTP/1.0 204 \r\nVia: x\r\n\r\n", Some(204)),
        (b"HTTP/1.1 300 Multiple Choices\r\n\r\n", Some(300)),
        (b"HTTP/1.1 200\r\n\r\n", None),
        (b"HTTP/2 200 OK\r\n\r\n", None),
        (b"HTTP/1.1 700 Far\r\n\r\n", None),
        (b"HTTP/1.1 200 O\x01K\r\n\r\n", None),
        (b"HTTP/1.1 200 OK\r\nno colon\r\n\r\n", None),
        (b"HTTP/1.1 200 OK\r\nBad Name: x\r\n\r\n", None),
        (b"HTTP/1.1 200 OK\n\n", None),
    ];
    for (answer, status) in cases {
        assert_eq!(read_of(answer.to_vec(), false).await, status, "{answer:?}");
    }
}

// websockets reads a line of 8192 bytes at most, its CRLF among them, and
// 128 header lines at most.
#[tokio::test]
async fn an_answer_is_bounded_as_websockets_bounds_it() {
    assert_eq!(read_of(status_line_of(8192), false).await, Some(200));
    assert_eq!(read_of(status_line_of(8193), false).await, None);
    let mut endless = b"HTTP/1.1 200 ".to_vec();
    endless.resize(1 << 20, b'x');
    assert_eq!(read_of(endless, true).await, None);
    assert_eq!(read_of(headers_of(128), false).await, Some(200));
    assert_eq!(read_of(headers_of(129), false).await, None);
}

// websockets reads a line to its first LF and refuses one without its CR
// at once: a proxy that keeps the connection open is not waited for.
#[tokio::test]
async fn a_line_without_its_cr_is_refused_at_once() {
    assert_eq!(read_of(b"HTTP/1.1 200 OK\n\n".to_vec(), true).await, None);
    let header = b"HTTP/1.1 200 OK\r\nVia: x\n\r\n".to_vec();
    assert_eq!(read_of(header, true).await, None);
}

// RFC 9110: what a proxy sends after its 2xx's head is the tunnel's. Rust
// keeps it; websockets drops it.
#[tokio::test]
async fn the_bytes_after_a_2xx_are_the_tunnel_s() {
    let proxy = Proxy::read("http://p.invalid:1").unwrap();
    let target = Target::read("ws://relay.example/").unwrap();
    let answer = b"HTTP/1.1 200 OK\r\n\r\nEXTRA".to_vec();
    let stream = proxy_answering(answer, true).await;
    let mut tunnel = proxy.through(stream, &target).await.unwrap();
    let mut kept = [0; 5];
    let read = tunnel.read_exact(&mut kept);
    tokio::time::timeout(Duration::from_secs(5), read)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&kept, b"EXTRA");
}

// Only a 2xx opens the tunnel: websockets' `200 <= status < 300`.
#[tokio::test]
async fn only_a_2xx_opens_the_tunnel() {
    let proxy = Proxy::read("http://p.invalid:1").unwrap();
    let target = Target::read("ws://relay.example/").unwrap();
    for (status, opens) in [(199, false), (200, true), (299, true), (300, false)] {
        let answer = format!("HTTP/1.1 {status} X\r\n\r\n").into_bytes();
        let stream = proxy_answering(answer, true).await;
        let through = proxy.through(stream, &target).await;
        match through {
            Ok(_) => assert!(opens, "{status} opens the tunnel"),
            Err(words) => {
                assert!(!opens, "{status}: {words}");
                assert_eq!(words, format!("proxy rejected connection: HTTP {status}"));
            }
        }
    }
}

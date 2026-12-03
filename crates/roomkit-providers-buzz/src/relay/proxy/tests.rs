//! websockets' proxy rules where no captured case reaches them: the
//! variable a secure relay reads, a SOCKS proxy named another way, the
//! words of a proxy refused, the `CONNECT` it is sent, the answers that
//! read.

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

#[tokio::test]
async fn an_answer_is_read_as_websockets_reads_a_proxy_s() {
    use tokio::io::AsyncWriteExt as _;
    use tokio::net::{TcpListener, TcpStream};

    let cases: [(&[u8], Option<u16>); 8] = [
        (b"HTTP/1.1 200 Connection established\r\n\r\n", Some(200)),
        (b"HTTP/1.0 204 \r\nVia: x\r\n\r\n", Some(204)),
        (b"HTTP/1.1 200\r\n\r\n", None),
        (b"HTTP/2 200 OK\r\n\r\n", None),
        (b"HTTP/1.1 700 Far\r\n\r\n", None),
        (b"HTTP/1.1 200 OK\r\nno colon\r\n\r\n", None),
        (b"HTTP/1.1 200 OK\r\nBad Name: x\r\n\r\n", None),
        (b"HTTP/1.1 200 OK\n\n", None),
    ];
    for (answer, status) in cases {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let serving = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            socket.write_all(answer).await.unwrap();
        });
        let mut stream = TcpStream::connect(address).await.unwrap();
        assert_eq!(answered(&mut stream).await, status, "{answer:?}");
        serving.await.unwrap();
    }
}

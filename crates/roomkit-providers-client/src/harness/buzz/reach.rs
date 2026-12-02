//! What stands between a relay source and the fake relay in a case that
//! reaches it otherwise than directly, as Python's capture wrote it: the
//! fakes' ports and the placeholders the fixture writes for them, the fake
//! proxy's script, and what it read.

use std::net::SocketAddr;

use serde_json::{Value, json};

use crate::harness::fake::{Body, Reply, Seen};

/// What stands for the user agent a client sends a proxy.
const USER_AGENT: &str = "<user agent>";

/// The ports of a case's fakes: the relay's, its other port (where a
/// redirect may send the source) and its port over TLS; the proxy's, plain
/// and over TLS; and one nothing listens on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ports {
    /// The relay's port: `<port>`.
    pub relay: u16,
    /// The relay's other port: `<other port>`.
    pub other: u16,
    /// The relay's port over TLS: `<tls port>`.
    pub tls: u16,
    /// The proxy's port: `<proxy port>`.
    pub proxy: u16,
    /// The proxy's port over TLS: `<proxy tls port>`.
    pub proxy_tls: u16,
    /// A port nothing listens on: `<closed port>`.
    pub closed: u16,
}

impl Ports {
    /// Each port the case has, with its placeholder: the relay's last, so
    /// that where the relay's URL names the closed port, `<port>` stands
    /// for it.
    fn placeholders(&self) -> Vec<(u16, &'static str)> {
        let all = [
            (self.other, "<other port>"),
            (self.tls, "<tls port>"),
            (self.proxy, "<proxy port>"),
            (self.proxy_tls, "<proxy tls port>"),
            (self.closed, "<closed port>"),
            (self.relay, "<port>"),
        ];
        all.into_iter().filter(|(port, _)| *port != 0).collect()
    }

    /// `text` with each port written as its placeholder where it names an
    /// address of the loopback: `127.0.0.1:<n>`, or `('127.0.0.1', <n>)`
    /// as Python writes an address.
    #[must_use]
    pub fn written(&self, text: &str) -> String {
        let mut text = text.to_owned();
        // The relay's placeholder wins where it shares its port.
        let mut written: Vec<(u16, &str)> = Vec::new();
        for (port, placeholder) in self.placeholders().into_iter().rev() {
            if !written.iter().any(|(taken, _)| *taken == port) {
                written.push((port, placeholder));
            }
        }
        for (port, placeholder) in written {
            for (address, written) in [
                (
                    format!("127.0.0.1:{port}"),
                    format!("127.0.0.1:{placeholder}"),
                ),
                (
                    format!("('127.0.0.1', {port})"),
                    format!("('127.0.0.1', {placeholder})"),
                ),
            ] {
                text = text.replace(&address, &written);
            }
        }
        text
    }

    /// `text` with each placeholder written as its port.
    #[must_use]
    pub fn placed(&self, text: &str) -> String {
        let mut text = text.to_owned();
        for (port, placeholder) in self.placeholders() {
            text = text.replace(placeholder, &port.to_string());
        }
        text
    }
}

/// The replies of the fake proxy a case's script names (`"tunnel"`,
/// `"closes"`, or a status), each tunnel carried to `relay`, the address
/// the source asks for.
#[must_use]
pub fn proxy_replies(script: &Value, relay: SocketAddr) -> Vec<Reply> {
    let replies = script.as_array().into_iter().flatten();
    replies
        .map(|reply| match (reply.as_str(), reply.as_u64()) {
            (Some("tunnel"), _) => Reply::Tunnel(relay),
            (Some("closes"), _) => Reply::Refused,
            (_, Some(status)) => Reply::Answer {
                status: u16::try_from(status).unwrap(),
                headers: Vec::new(),
                body: Body::Whole(Vec::new()),
            },
            _ => panic!("a proxy's reply the harness does not read: {reply}"),
        })
        .collect()
}

/// The requests the fake proxy read, as the fixture writes them: the
/// method, the target and the header lines in order, the user agent
/// written `<user agent>`, each port its placeholder.
#[must_use]
pub fn proxied(seen: &[Seen], ports: &Ports) -> Value {
    let requests = seen.iter().map(|request| {
        let lines = request.lines.iter().map(|(name, value)| {
            let value = if name == "user-agent" {
                USER_AGENT.to_owned()
            } else {
                ports.written(value)
            };
            json!([name, value])
        });
        json!({
            "method": request.method,
            "target": ports.written(&request.target),
            "headers": lines.collect::<Vec<_>>(),
        })
    });
    Value::Array(requests.collect())
}

#[cfg(test)]
mod tests {
    use super::Ports;

    #[test]
    fn each_port_is_written_as_its_placeholder() {
        let ports = Ports {
            relay: 40001,
            other: 40002,
            closed: 40001,
            proxy: 40003,
            ..Ports::default()
        };
        let text = "127.0.0.1:40001 ('127.0.0.1', 40002) http://127.0.0.1:40003";
        let written = ports.written(text);
        assert_eq!(
            written,
            "127.0.0.1:<port> ('127.0.0.1', <other port>) http://127.0.0.1:<proxy port>"
        );
        assert_eq!(
            ports.placed("ws://127.0.0.1:<port>"),
            "ws://127.0.0.1:40001"
        );
    }
}

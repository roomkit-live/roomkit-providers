//! A secure relay through a proxy reached over TLS, which no case
//! captures. websockets reaches an `https` proxy over TLS, sends it the
//! same `CONNECT`, and opens the relay's TLS within the proxy's: the relay
//! and the proxy read what they read of the same relay through a plain
//! proxy, which a case captures.

use roomkit_providers_client::harness::sms::webhook::{self, Checks};
use serde_json::{Value, json};

use super::{Ending, INBOUND, PATIENCE, offered, session};

/// The case of a secure relay through a plain proxy.
const THROUGH_A_PLAIN_PROXY: &str = "a_secure_relay_through_the_https_proxy_variable";

#[tokio::test]
async fn a_secure_relay_through_a_proxy_over_tls_is_as_through_a_plain_one() {
    let mut fixture: Value = serde_json::from_str(INBOUND).unwrap();
    let cases = fixture["cases"].as_array_mut().unwrap();
    cases.retain(|case| case["name"] == THROUGH_A_PLAIN_PROXY);
    let over_tls = json!("https://127.0.0.1:<proxy tls port>");
    cases[0]["request"]["environment"]["https_proxy"] = over_tls;
    offered::set_apart(&mut fixture);
    let checks = Checks::read(&fixture.to_string());
    let check = checks.case(THROUGH_A_PLAIN_PROXY);
    let replayed = tokio::time::timeout(PATIENCE, session(check, Ending::Stopped)).await;
    let gave = replayed.expect("the session does not end");
    let named = webhook::Named {
        questioned_otherwise: &[],
        by_its_own_rule: &[],
        not_ported: &[],
    };
    let counts = webhook::replayed_or_named(&checks, &named, |_| Some(gave.clone()));
    assert_eq!(counts, (1, 0));
}

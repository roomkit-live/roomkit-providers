//! The extensions each upgrade offers, the one difference every session
//! shows, named here once rather than case by case: RoomKit's source
//! (websockets) offers compression, permessage-deflate; the crate's
//! (tungstenite) offers no extension.
//!
//! A relay that compresses talks compressed to RoomKit's source and plain
//! to the crate's. A message past the 1 MiB limit is then closed on in
//! other words: the crate says `frame with <size> bytes exceeds limit of
//! 1048576 bytes` of the plain frame it read, where websockets, which
//! checks the compressed frame first, names that frame's size where it is
//! past the limit, and no size where only the message it decompresses is
//! (`frame exceeds limit of 1048576 bytes`). The capture's fake agrees
//! to no extension, so every frame of the cases is plain to both sources:
//! `a_frame_over_the_size_limit` closes in the same words only for that.

use std::sync::Arc;

use roomkit_providers_client::harness::buzz::relay::RelayFake;
use roomkit_providers_client::harness::buzz::session::Handled;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::http::header::SEC_WEBSOCKET_EXTENSIONS;

use super::{Checked, Ending, INBOUND, PATIENCE, checks, session};

/// What websockets offers in every upgrade, where tungstenite offers
/// nothing: the crate's source never compresses.
pub(super) const PYTHON_OFFERS: &str = "permessage-deflate; client_max_window_bits";

/// Takes the extensions each connection of the inbound `fixture` offered
/// out of it, and returns how many connections it took them from. Fails
/// unless every connection offered websockets' offer: another offer is a
/// difference this one does not name. What the crate's connections offer
/// stays to compare: Python's offer set apart, it is none.
pub(super) fn set_apart(fixture: &mut Value) -> usize {
    let mut offered = 0;
    for case in fixture["cases"].as_array_mut().unwrap() {
        let name = case["name"].clone();
        let connections = case["expected"].get_mut("connections");
        let connections = connections.and_then(Value::as_array_mut);
        for connection in connections.into_iter().flatten() {
            let extensions = connection.as_object_mut().unwrap().remove("extensions");
            assert_eq!(extensions, Some(Value::from(PYTHON_OFFERS)), "{name}");
            offered += 1;
        }
    }
    offered
}

/// How many connections the inbound cases record.
const OFFERING: usize = 274;

#[test]
fn every_connection_python_made_offered_compression() {
    let mut fixture: Value = serde_json::from_str(INBOUND).unwrap();
    assert_eq!(set_apart(&mut fixture), OFFERING);
}

#[tokio::test]
async fn python_offers_compression_where_the_crate_offers_none() {
    let fixture: Value = serde_json::from_str(INBOUND).unwrap();
    let cases = fixture["cases"].as_array().unwrap();
    let python = cases.iter().find(|case| case["name"] == "a_session");
    let python = &python.unwrap()["expected"]["connections"][0];
    assert_eq!(python["extensions"], PYTHON_OFFERS);
    let checks = checks();
    let replayed = session(checks.case("a_session"), Ending::Stopped);
    let gave = tokio::time::timeout(PATIENCE, replayed).await;
    let gave = gave.expect("the session does not end");
    assert_eq!(gave["connections"][0].get("extensions"), None);
}

// What the crate offers is read, not assumed: the fake records an offer.
#[tokio::test]
async fn the_fake_records_the_extensions_an_upgrade_offers() {
    let handled: Handled = Arc::new(|_| Box::pin(async {}));
    let refused = [json!({"upgrade_refused": 403})];
    let mut fake = RelayFake::serving(&refused, handled, false, None).await;
    let url = format!("ws://127.0.0.1:{}/", fake.port());
    let mut request = url.into_client_request().unwrap();
    let offer = HeaderValue::from_static(PYTHON_OFFERS);
    let headers = request.headers_mut();
    headers.insert(SEC_WEBSOCKET_EXTENSIONS, offer);
    assert!(tokio_tungstenite::connect_async(request).await.is_err());
    fake.script().stopped();
    let connections = tokio::time::timeout(PATIENCE, fake.connections::<Checked>()).await;
    assert_eq!(connections.unwrap()[0]["extensions"], PYTHON_OFFERS);
}

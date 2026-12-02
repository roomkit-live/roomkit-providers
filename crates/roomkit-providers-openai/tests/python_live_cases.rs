//! The GPT-Live harness serves the WebSocket transcripts recorded on Python.
//! The client here only exercises the harness. A provider can use the same
//! fixture to compare its own wire messages and callbacks to Python's.
use futures_util::{SinkExt, StreamExt};
use roomkit_providers_client::harness::websocket::{Close, Frame, WebSocketPeer};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{Message, protocol::CloseFrame},
};

#[derive(Deserialize)]
struct Fixture {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    frames: Vec<Frame>,
    expected: Expected,
}

#[derive(Deserialize)]
struct Expected {
    events: Vec<Value>,
    state: String,
}

async fn check_frames(case: &Case) -> Result<(), Box<dyn std::error::Error>> {
    let peer = WebSocketPeer::serving(case.frames.clone()).await;
    let (mut socket, _) = connect_async(peer.url()).await?;
    for frame in &case.frames {
        match frame {
            Frame::Client(event) => socket.send(Message::text(event.to_string())).await?,
            Frame::Server(event) => {
                let message = socket
                    .next()
                    .await
                    .ok_or("unexpected end of session")??
                    .into_text()?;
                assert_eq!(&serde_json::from_str::<Value>(&message)?, event);
            }
            Frame::ClientClose(close) => {
                socket.close(close.as_ref().map(CloseFrame::from)).await?;
                assert!(matches!(socket.next().await, Some(Ok(Message::Close(_)))));
            }
            Frame::ServerClose(wanted) => {
                let Some(Ok(Message::Close(Some(close)))) = socket.next().await else {
                    return Err(format!("expected server close for {}", case.name).into());
                };
                assert_eq!(close, CloseFrame::from(wanted));
                socket.flush().await?;
            }
        }
    }
    peer.finish().await?;
    Ok(())
}

#[tokio::test]
async fn replay_python_sessions() {
    let fixture: Fixture =
        serde_json::from_str(include_str!("fixtures/python_live_cases.json")).unwrap();
    let cases = fixture.cases;
    assert_eq!(
        cases.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
        [
            "hosted_tool_result",
            "integrator_delegation",
            "rejected_start",
            "peer_closes"
        ]
    );
    for case in cases {
        check_frames(&case).await.unwrap();
        assert_eq!(case.expected.state, "ended");
        let events = &case.expected.events;
        match case.name.as_str() {
            "hosted_tool_result" => {
                assert!(events.contains(&json!(["tool", "call-1", "lookup", {}])));
            }
            "integrator_delegation" => {
                assert!(events.contains(&json!(["delegation", "delegation-1", "integrator"])));
            }
            "rejected_start" => assert_eq!(
                events,
                &[json!([
                    "connect_error",
                    "GPT-Live session failed to start: bad_model: unknown model"
                ])]
            ),
            "peer_closes" => assert_eq!(events, &[json!(["error", "connection_closed"])]),
            _ => unreachable!(),
        }
    }
}

#[tokio::test]
async fn an_unexpected_client_message_fails_at_its_position() {
    let peer = WebSocketPeer::serving(vec![
        Frame::Server(json!({"type":"ready"})),
        Frame::Client(json!({"type":"session.start"})),
        Frame::ClientClose(None),
    ])
    .await;
    let (mut socket, _) = connect_async(peer.url()).await.unwrap();
    let _ready = socket.next().await.unwrap().unwrap();
    socket
        .send(Message::text(r#"{"type":"session.close"}"#))
        .await
        .unwrap();
    let error = peer.finish().await.unwrap_err();
    assert!(
        error.contains("frame 2")
            && error.contains("session.start")
            && error.contains("session.close"),
        "{error}"
    );
}

#[tokio::test]
async fn a_premature_close_fails_a_pending_client_message() {
    let peer = WebSocketPeer::serving(vec![
        Frame::Client(json!({"type":"session.start"})),
        Frame::ClientClose(None),
    ])
    .await;
    let (mut socket, _) = connect_async(peer.url()).await.unwrap();
    socket.close(None).await.unwrap();
    assert!(peer.finish().await.unwrap_err().contains("frame 1"));
}

#[tokio::test]
async fn a_wrong_close_code_or_reason_fails_the_session() {
    for (code, reason) in [(1011, ""), (1000, "different")] {
        let peer = WebSocketPeer::serving(vec![Frame::ClientClose(Some(Close {
            code: 1000,
            reason: String::new(),
        }))])
        .await;
        let (mut socket, _) = connect_async(peer.url()).await.unwrap();
        socket
            .close(Some(CloseFrame {
                code: code.into(),
                reason: reason.into(),
            }))
            .await
            .unwrap();
        assert!(peer.finish().await.unwrap_err().contains("frame 1"));
    }
}

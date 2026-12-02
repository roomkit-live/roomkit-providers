//! A participant connects through an actual HTTP upgrade.
#![expect(
    clippy::unwrap_used,
    reason = "fixture setup and observations must succeed"
)]
use axum::{Router, extract::WebSocketUpgrade, http::HeaderMap, routing::get};
use bytes::Bytes;
use futures_util::{FutureExt, SinkExt, StreamExt};
use roomkit::{
    ChannelError,
    model::Metadata,
    voice::{VoiceAudio, VoiceBackend, VoiceSession, VoiceSessionOptions},
};
use roomkit_providers_websocket::{
    AudioFormat, MAX_INBOUND_AUDIO_FRAME_BYTES, WebSocketConnection, WebSocketRealtimeTransport,
};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::mpsc,
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Message, client::IntoClientRequest},
};
type Client = WebSocketStream<MaybeTlsStream<TcpStream>>;
type Admission = Result<Arc<WebSocketConnection>, ChannelError>;

fn named_session(id: &str) -> Arc<VoiceSession> {
    Arc::new(VoiceSession::new(
        id.into(),
        "room".parse().unwrap(),
        "participant".parse().unwrap(),
        "voice".parse().unwrap(),
        VoiceSessionOptions::default(),
    ))
}
async fn connect(
    transport: WebSocketRealtimeTransport,
    session: Arc<VoiceSession>,
) -> (Client, Admission) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let app = Router::new().route(
        "/",
        get(move |ws: WebSocketUpgrade, headers: HeaderMap| {
            let (transport, session, tx) = (transport.clone(), Arc::clone(&session), tx.clone());
            async move {
                ws.on_upgrade(move |socket| async move {
                    let connection = Arc::new(WebSocketConnection::new(socket, headers));
                    let result = transport
                        .accept_shared(session, Arc::<WebSocketConnection>::clone(&connection))
                        .await;
                    tx.send(result.map(|()| connection)).unwrap();
                })
            }
        }),
    );
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let mut request = url.into_client_request().unwrap();
    request
        .headers_mut()
        .insert("x-participant", "listener".parse().unwrap());
    let client = connect_async(request).await.unwrap().0;
    let outcome = rx.recv().await.unwrap();
    server.abort();
    (client, outcome)
}

#[test]
fn name_and_default_wire_format() {
    let transport = WebSocketRealtimeTransport::default();
    assert_eq!(transport.name(), "WebSocketRealtimeTransport");
    assert_eq!(transport.audio_format(), AudioFormat::Binary);
}

#[tokio::test]
async fn authentication_rejection_leaves_the_session_available() {
    let transport = WebSocketRealtimeTransport::new(
        AudioFormat::Binary,
        Some(Arc::new(|_| Box::pin(async { Ok(None) }))),
    );
    let session = named_session("listener");
    let (_, denied) = connect(transport.clone(), Arc::clone(&session)).await;
    assert_eq!(
        denied
            .unwrap_err()
            .downcast::<std::io::Error>()
            .unwrap()
            .kind(),
        std::io::ErrorKind::PermissionDenied
    );
    transport.disconnect(&session).await.unwrap();
    transport.close().await.unwrap();
}

#[tokio::test]
async fn accepted_socket_isolated_by_session_and_notifies_disconnect_once() {
    tokio::time::timeout(Duration::from_secs(5), exchange())
        .await
        .unwrap();
}
async fn exchange() {
    let transport = WebSocketRealtimeTransport::new(
        AudioFormat::Base64Json,
        Some(Arc::new(|conn| {
            Box::pin(async move {
                let participant = conn.headers().get("x-participant").unwrap().to_str()?;
                Ok(Some(Metadata::from_iter([(
                    "user".into(),
                    json!(participant),
                )])))
            })
        })),
    );
    let (send, mut audio) = mpsc::unbounded_channel();
    let off = transport
        .on_audio_received(Arc::new(move |owner, data| {
            send.send((owner, data)).unwrap();
            Box::pin(async { Ok(()) })
        }))
        .unwrap();
    let (send, mut closed) = mpsc::unbounded_channel();
    let _remove = transport.on_client_disconnected(Arc::new(move |owner| {
        send.send(owner).unwrap();
    }));
    let (owner, impostor) = (named_session("example"), named_session("example"));
    let (mut client, admitted) = connect(transport.clone(), Arc::clone(&owner)).await;
    let handle = admitted.unwrap();
    assert_eq!(
        owner.metadata.lock().unwrap().get("user"),
        Some(&json!("listener"))
    );
    client
        .send(Message::binary(vec![0; MAX_INBOUND_AUDIO_FRAME_BYTES + 1]))
        .await
        .unwrap();
    client.send(Message::text("not json")).await.unwrap();
    client
        .send(Message::text(r#"{"type":"audio","data":"EAAgAA=="}"#))
        .await
        .unwrap();
    let (observed, pcm) = audio.recv().await.unwrap();
    assert!(Arc::ptr_eq(&owner, &observed));
    assert_eq!(pcm.as_ref(), &[16, 0, 32, 0]);
    transport.disconnect(&impostor).await.unwrap();
    transport
        .send_message(&impostor, Metadata::default())
        .await
        .unwrap();
    transport
        .send_audio(&owner, VoiceAudio::Bytes(pcm))
        .await
        .unwrap();
    let response = client.next().await.unwrap().unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(response.to_text().unwrap()).unwrap(),
        json!({"type":"audio","data":"EAAgAA=="})
    );
    off();
    client
        .send(Message::binary(Bytes::from_static(b"ignored")))
        .await
        .unwrap();
    client.close(None).await.unwrap();
    handle.closed().await;
    assert!(Arc::ptr_eq(&closed.recv().await.unwrap(), &owner));
    assert!(audio.try_recv().is_err());
    transport.close().await.unwrap();
    assert!(closed.try_recv().is_err());
}

#[tokio::test]
async fn one_participants_reader_waits_for_another_participants_disconnect() {
    let transport = WebSocketRealtimeTransport::default();
    let other = named_session("other");
    let (_other_socket, admission) = connect(transport.clone(), Arc::clone(&other)).await;
    let other_connection = admission.unwrap();
    let (client, admission) = connect(transport.clone(), named_session("caller")).await;
    let _handle = admission.unwrap();
    let (send, mut observations) = mpsc::unbounded_channel();
    let disconnect = transport.clone();
    let off = transport
        .on_audio_received(Arc::new(move |_, _| {
            let (disconnect, target, handle, send) = (
                disconnect.clone(),
                Arc::clone(&other),
                Arc::clone(&other_connection),
                send.clone(),
            );
            Box::pin(async move {
                disconnect.disconnect(&target).await?;
                send.send(handle.closed().now_or_never().is_some())?;
                Ok(())
            })
        }))
        .unwrap();
    let mut client = client;
    client
        .send(Message::binary([0, 0].as_slice()))
        .await
        .unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(3), observations.recv())
            .await
            .unwrap(),
        Some(true)
    );
    off();
    transport.close().await.unwrap();
}

#[tokio::test]
async fn a_panicking_observer_does_not_strand_the_socket_or_its_other_observers() {
    let transport = WebSocketRealtimeTransport::default();
    let _audio =
        transport.on_audio_received(Arc::new(|_, _| std::panic::panic_any("audio observer")));
    let (send, mut calls) = mpsc::unbounded_channel();
    let _next = transport.on_audio_received(Arc::new(move |_, _| {
        send.send(()).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let _off = transport
        .on_client_disconnected(Arc::new(|_| std::panic::panic_any("disconnect observer")));
    let (mut client, admission) = connect(transport.clone(), named_session("caller")).await;
    let conn = admission.unwrap();
    client
        .send(Message::binary([0, 0].as_slice()))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), calls.recv())
        .await
        .unwrap()
        .unwrap();
    client.close(None).await.unwrap();
    tokio::time::timeout(Duration::from_secs(3), conn.closed())
        .await
        .unwrap();
    transport.close().await.unwrap();
}

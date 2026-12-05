//! One local wire exchange per side. The test exercises the real Rust adapters.
use futures_util::{SinkExt, StreamExt};
use roomkit::ChannelError;
use serde_json::{Value, json};
use std::net::SocketAddr;
use tokio::{
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};
use tokio_tungstenite::{WebSocketStream, accept_async, tungstenite::Message};

pub(super) enum Vendor {
    GradiumStt,
    Flux,
    GradiumTts(Option<&'static str>),
    ElevenLabs,
}

type Peer = WebSocketStream<TcpStream>;
pub(super) async fn serve(
    vendor: Vendor,
) -> Result<(SocketAddr, JoinHandle<Result<(), ChannelError>>), ChannelError> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let task = tokio::spawn(async move {
        let mut ws = accept_async(listener.accept().await?.0).await?;
        match vendor {
            Vendor::GradiumStt | Vendor::Flux => recognize(&mut ws, &vendor).await,
            Vendor::GradiumTts(_) | Vendor::ElevenLabs => synthesize(&mut ws, &vendor).await,
        }
    });
    Ok((addr, task))
}
async fn message(ws: &mut Peer) -> Result<Value, ChannelError> {
    let m = ws.next().await.ok_or("missing client request")??;
    Ok(serde_json::from_str(m.to_text()?)?)
}
async fn send(ws: &mut Peer, msg: Value) -> Result<(), ChannelError> {
    Ok(ws.send(Message::text(msg.to_string())).await?)
}
async fn recognize(ws: &mut Peer, vendor: &Vendor) -> Result<(), ChannelError> {
    if matches!(vendor, Vendor::Flux) {
        assert!(ws.next().await.ok_or("missing PCM")??.is_binary());
        loop {
            let packet = ws.next().await.ok_or("missing end of audio")??;
            if packet.is_text() {
                assert_eq!(
                    serde_json::from_str::<Value>(packet.to_text()?)?["type"],
                    "ForceEndTurn"
                );
                break;
            }
            assert!(packet.is_binary());
        }
        assert_eq!(message(ws).await?["type"], "CloseStream");
        send(
            ws,
            json!({"type":"TurnInfo","event":"EndOfTurn","transcript":"Hello","turn_index":0}),
        )
        .await?;
        ws.close(None).await?;
    } else {
        assert_eq!(message(ws).await?["input_format"], "pcm_16000");
        send(ws, json!({"type":"ready"})).await?;
        assert_eq!(message(ws).await?["type"], "audio");
        loop {
            let packet = message(ws).await?;
            if packet["type"] == "end_of_stream" {
                break;
            }
            assert_eq!(packet["type"], "audio");
        }
        send(ws, json!({"type":"text","text":"Hello"})).await?;
        send(ws, json!({"type":"end_of_stream"})).await?;
    }
    Ok(())
}
async fn synthesize(ws: &mut Peer, vendor: &Vendor) -> Result<(), ChannelError> {
    let open = message(ws).await?;
    let gradium = matches!(vendor, Vendor::GradiumTts(_));
    if gradium {
        assert_eq!(open["type"], "setup");
        send(ws, json!({"type":"ready","sample_rate":16000})).await?;
    } else {
        assert!(open["voices"].is_array());
    }
    let generated = matches!(vendor, Vendor::GradiumTts(None));
    let mut sent_first_audio = false;
    let mut reply = String::new();
    loop {
        let m = message(ws).await?;
        if m["close_socket"] == true || m["type"] == "end_of_stream" {
            break;
        }
        let text = if gradium {
            m["text"].as_str()
        } else {
            m.pointer("/inputs/0/text").and_then(Value::as_str)
        };
        let text = text.ok_or("missing synthesis text")?;
        reply.push_str(text);
        if generated && !sent_first_audio && !text.trim().is_empty() {
            send(ws, json!({"type":"audio","audio":"AQI="})).await?;
            sent_first_audio = true;
        }
    }
    match vendor {
        Vendor::GradiumTts(None) => assert!(sent_first_audio, "empty model response"),
        Vendor::GradiumTts(Some(expected)) => assert_eq!(reply.trim(), *expected),
        Vendor::ElevenLabs => assert_eq!(reply.trim(), "Hello there."),
        Vendor::GradiumStt | Vendor::Flux => return Err("expected a synthesis peer".into()),
    }
    if gradium {
        let remaining = if sent_first_audio { "AwQ=" } else { "AQIDBA==" };
        send(ws, json!({"type":"audio","audio":remaining})).await?;
        send(ws, json!({"type":"end_of_stream"})).await
    } else {
        send(ws, json!({"audio":"AQIDBA==","is_final":true})).await
    }
}

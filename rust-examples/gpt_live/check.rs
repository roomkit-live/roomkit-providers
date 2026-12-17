//! Two identifiable audio round trips on one WebSocket and an acknowledged upstream hangup.
use super::{mock, server};
use futures_util::{SinkExt, StreamExt};
use roomkit::ChannelError;
use serde_json::Value;
use std::net::SocketAddr;
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Error, Message, client::IntoClientRequest, handshake::client::Request},
};

type Client = WebSocketStream<MaybeTlsStream<TcpStream>>;

fn request(address: SocketAddr, origin: &str) -> Result<Request, ChannelError> {
    let mut request = format!("ws://{address}/ws").into_client_request()?;
    request.headers_mut().insert("origin", origin.parse()?);
    Ok(request)
}

async fn refused(request: Request) -> Result<(), ChannelError> {
    if matches!(connect_async(request).await, Err(Error::Http(response)) if response.status() == 403)
    {
        return Ok(());
    }
    Err("expected rejection before joining a voice session".into())
}

async fn started(browser: &mut Client) -> Result<(), ChannelError> {
    while let Some(message) = browser.next().await {
        match message? {
            Message::Text(text)
                if serde_json::from_str::<Value>(&text)?
                    .get("type")
                    .and_then(Value::as_str)
                    == Some("session_started") =>
            {
                return Ok(());
            }
            Message::Close(_) => break,
            Message::Text(_)
            | Message::Binary(_)
            | Message::Ping(_)
            | Message::Pong(_)
            | Message::Frame(_) => {}
        }
    }
    Err("closed before session_started".into())
}

async fn exchange(browser: &mut Client, sample: i16) -> Result<(), ChannelError> {
    // Twenty milliseconds at the browser's 16 kHz capture rate become twenty
    // milliseconds at 24 kHz playback. Constant PCM stays identical after interpolation.
    browser
        .send(Message::binary(sample.to_le_bytes().repeat(320)))
        .await?;
    while let Some(message) = browser.next().await {
        match message? {
            Message::Binary(bytes) if bytes.as_ref() == sample.to_le_bytes().repeat(480) => {
                return Ok(());
            }
            Message::Binary(_) => return Err("wrong 24 kHz PCM for this turn".into()),
            Message::Close(_) => break,
            Message::Text(_) | Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {}
        }
    }
    Err("closed before audio reply".into())
}

pub(super) async fn two_turns() -> Result<(), ChannelError> {
    let (upstream, config) = mock::endpoint().await?;
    let remote = tokio::spawn(async move { mock::echo(upstream.accept().await?.0).await });
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let address = listener.local_addr()?;
    let site = tokio::spawn(server::serve(
        listener,
        super::call::ProviderConfig::OpenAI(Box::new(config)),
        true,
    ));
    let origin = format!("http://{address}");
    refused(request(address, "http://foreign.invalid")?).await?;
    let mut foreign_host = request(address, &origin)?;
    foreign_host
        .headers_mut()
        .insert("host", "foreign.invalid".parse()?);
    refused(foreign_host).await?;
    let (mut browser, _) = connect_async(request(address, &origin)?).await?;
    started(&mut browser).await?;
    for sample in [4096, -8192] {
        exchange(&mut browser, sample).await?;
    }
    browser.close(None).await?;
    if remote.await?? != 2 {
        return Err("the two turns did not share one upstream call".into());
    }
    site.abort();
    Ok(())
}

#[cfg(test)]
#[tokio::test]
async fn gemini_browser_audio_and_upstream_hangup() -> Result<(), ChannelError> {
    use roomkit_providers_gemini::live::GeminiLiveConfig;
    use serde_json::json;
    use tokio_tungstenite::accept_async;

    let upstream = TcpListener::bind(("127.0.0.1", 0)).await?;
    let mut config = GeminiLiveConfig::new("offline");
    config.base_url = format!("ws://{}", upstream.local_addr()?);
    let (played, playback) = tokio::sync::oneshot::channel();
    let remote = tokio::spawn(async move {
        let mut socket = accept_async(upstream.accept().await?.0).await?;
        let setup = socket.next().await.ok_or("missing setup")??;
        let setup: Value = serde_json::from_str(setup.to_text()?)?;
        assert_eq!(
            setup.pointer("/setup/model"),
            Some(&json!("models/gemini-4-live"))
        );
        mock::send(&mut socket, json!({"setupComplete":{}})).await?;
        let pcm = socket.next().await.ok_or("missing audio")??;
        let pcm: Value = serde_json::from_str(pcm.to_text()?)?;
        assert_eq!(
            pcm.pointer("/realtimeInput/audio"),
            Some(&json!({"mimeType":"audio/pcm;rate=16000","data":"AQA="}))
        );
        mock::send(
            &mut socket,
            json!({"serverContent":{"modelTurn":{"parts":[{"inlineData":{
            "mimeType":"audio/pcm;rate=24000","data":"AgA="
        }}]},"turnComplete":true}}),
        )
        .await?;
        playback.await?;
        // A close without a GoAway is a lost connection: the call tries to
        // resume, finds no server, then ends.
        socket.close(None).await?;
        Ok::<_, ChannelError>(())
    });

    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let address = listener.local_addr()?;
    let site = tokio::spawn(server::serve(
        listener,
        super::call::ProviderConfig::Gemini(config),
        false,
    ));
    // Five refused attempts to resume wait 7.5 s between them.
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        let (mut browser, _) =
            connect_async(request(address, &format!("http://{address}"))?).await?;
        started(&mut browser).await?;
        browser.send(Message::binary(vec![1, 0])).await?;
        let mut played = Some(played);
        while let Some(frame) = browser.next().await.transpose()? {
            match frame {
                Message::Binary(pcm) => {
                    assert_eq!(pcm.as_ref(), &[2, 0]);
                    if let Some(signal) = played.take() {
                        let _sent = signal.send(());
                    }
                }
                Message::Text(text)
                    if serde_json::from_str::<Value>(&text)?.get("type")
                        == Some(&json!("session_ended")) =>
                {
                    assert!(played.is_none());
                    return Ok::<_, ChannelError>(());
                }
                Message::Text(_) | Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {}
                Message::Close(_) => break,
            }
        }
        Err("browser disconnected before session_ended".into())
    })
    .await??;
    remote.await??;
    site.abort();
    Ok(())
}

#[cfg(test)]
#[tokio::test]
async fn fish_browser_audio_and_hangup() -> Result<(), ChannelError> {
    use roomkit_providers_fish_audio::FishAudioRealtimeConfig;
    use serde_json::json;
    use tokio_tungstenite::accept_async;

    let upstream = TcpListener::bind(("127.0.0.1", 0)).await?;
    let mut config = FishAudioRealtimeConfig::new("offline");
    config.base_url = format!("ws://{}", upstream.local_addr()?);
    let remote = tokio::spawn(async move {
        let mut socket = accept_async(upstream.accept().await?.0).await?;
        let setup = socket.next().await.ok_or("missing setup")??;
        let setup: Value = serde_json::from_str(setup.to_text()?)?;
        assert_eq!(
            setup.pointer("/session/audio/input/format/rate"),
            Some(&json!(16000))
        );
        assert_eq!(
            setup.pointer("/session/audio/output/format/rate"),
            Some(&json!(24000))
        );
        mock::send(&mut socket, json!({"type":"session.created"})).await?;
        mock::send(&mut socket, json!({"type":"session.updated"})).await?;
        let pcm = socket.next().await.ok_or("missing audio")??;
        let pcm: Value = serde_json::from_str(pcm.to_text()?)?;
        assert_eq!(
            pcm,
            json!({"type":"input_audio_buffer.append","audio":"AQA="})
        );
        mock::send(&mut socket, json!({"type":"response.created"})).await?;
        mock::send(
            &mut socket,
            json!({"type":"response.output_audio.delta","delta":"AgA="}),
        )
        .await?;
        mock::send(
            &mut socket,
            json!({"type":"response.done","response":{"status":"completed"}}),
        )
        .await?;
        assert!(matches!(
            socket.next().await.transpose()?,
            Some(Message::Close(_))
        ));
        Ok::<_, ChannelError>(())
    });
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let address = listener.local_addr()?;
    let site = tokio::spawn(server::serve(
        listener,
        super::call::ProviderConfig::Fish(config),
        false,
    ));
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        let (mut browser, _) =
            connect_async(request(address, &format!("http://{address}"))?).await?;
        started(&mut browser).await?;
        browser.send(Message::binary(vec![1, 0])).await?;
        while let Some(frame) = browser.next().await.transpose()? {
            if let Message::Binary(pcm) = frame {
                assert_eq!(pcm.as_ref(), &[2, 0]);
                browser.close(None).await?;
                return remote.await?;
            }
        }
        Err("browser disconnected before Fish Audio playback".into())
    })
    .await??;
    site.abort();
    Ok(())
}

#[cfg(test)]
#[tokio::test]
async fn duplex_browser_and_server_can_each_end_the_call() -> Result<(), ChannelError> {
    use roomkit_providers_gemini::live::GeminiLiveConfig;
    use serde_json::json;
    use tokio_tungstenite::accept_async;

    for server_ends in [false, true] {
        let upstream = TcpListener::bind(("127.0.0.1", 0)).await?;
        let mut config = GeminiLiveConfig::new("offline");
        config.base_url = format!("ws://{}", upstream.local_addr()?);
        config.model = "gemini-live-duplex-1".into();
        let (played, playback) = tokio::sync::oneshot::channel();
        let remote = async move {
            let mut socket = accept_async(upstream.accept().await?.0).await?;
            let setup = socket.next().await.ok_or("missing setup")??;
            let setup: Value = serde_json::from_str(setup.to_text()?)?;
            assert_eq!(setup["event_type"], "interaction.create");
            assert_eq!(setup["model"], "gemini-live-duplex-1");
            mock::send(
                &mut socket,
                json!({"event_type":"interaction.created","interaction_id":"int"}),
            )
            .await?;
            loop {
                let frame = socket.next().await.ok_or("missing microphone")??;
                let pcm: Value = serde_json::from_str(frame.to_text()?)?;
                assert_eq!(pcm["event_type"], "input.audio.append");
                if pcm["data"] == "AQA=" {
                    break;
                }
            }
            mock::send(
                &mut socket,
                json!({"event_type":"output.audio.append","data":"ACA="}),
            )
            .await?;
            playback.await?;
            if !server_ends {
                loop {
                    let frame = socket.next().await.ok_or("missing completion")??;
                    let event: Value = serde_json::from_str(frame.to_text()?)?;
                    if event["event_type"] == "interaction.complete" {
                        break;
                    }
                    assert_eq!(event["event_type"], "input.audio.append");
                }
            }
            mock::send(&mut socket, json!({"event_type":"interaction.completed"})).await?;
            while let Some(message) = socket.next().await.transpose()? {
                if matches!(message, Message::Close(_)) {
                    return Ok::<_, ChannelError>(());
                }
            }
            Err("missing upstream close".into())
        };
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let address = listener.local_addr()?;
        let site = tokio::spawn(server::serve(
            listener,
            super::call::ProviderConfig::Gemini(config),
            false,
        ));
        let client = async move {
            let (mut browser, _) =
                connect_async(request(address, &format!("http://{address}"))?).await?;
            started(&mut browser).await?;
            browser.send(Message::binary(vec![1, 0])).await?;
            let mut played = Some(played);
            while let Some(frame) = browser.next().await.transpose()? {
                if let Message::Binary(pcm) = frame {
                    assert_eq!(pcm.as_ref(), &[0, 32]);
                    played
                        .take()
                        .ok_or("duplicate audio")?
                        .send(())
                        .map_err(|()| "lost playback")?;
                    if !server_ends {
                        browser.close(None).await?;
                        return Ok::<_, ChannelError>(());
                    }
                } else if let Message::Text(text) = frame
                    && serde_json::from_str::<Value>(&text)?["type"] == "session_ended"
                {
                    assert!(server_ends && played.is_none());
                    return Ok(());
                }
            }
            Err("Duplex browser session ended early".into())
        };
        let result = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::try_join!(remote, Box::pin(client))
        })
        .await;
        site.abort();
        result??;
    }
    Ok(())
}

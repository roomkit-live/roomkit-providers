//! Replay overlapping Meta turns on a local WebSocket and a batch on a local HTTP peer.
use futures_util::{SinkExt, StreamExt, TryStreamExt, stream};
use roomkit::{
    ChannelError,
    voice::{AudioChunk, SttAudio, SttProvider},
};
use roomkit_providers_meta::{MetaSttConfig, MetaSttMode, MetaSttProvider};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::{
    accept_async,
    tungstenite::{
        Message,
        protocol::{CloseFrame, frame::coding::CloseCode},
    },
};
fn config() -> MetaSttConfig {
    let mut config = MetaSttConfig::new("test-token");
    config.mode = MetaSttMode::Diarization;
    config.language_bias = vec!["French".into()];
    config
}
#[tokio::test]
async fn overlapping_turns_keep_their_own_speaker_until_the_server_drains()
-> Result<(), ChannelError> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let mut config = config();
    config.realtime_url = format!("ws://{}/v1/asr/realtime", listener.local_addr()?);
    let server = tokio::spawn(async move {
        let mut ws = accept_async(listener.accept().await?.0).await?;
        let setup: Value =
            serde_json::from_str(ws.next().await.ok_or("no handshake")??.to_text()?)?;
        assert_eq!(setup.get("mode"), Some(&json!("DIARIZATION")));
        assert_eq!(
            setup.pointer("/authorization/accessToken"),
            Some(&json!("Bearer test-token"))
        );
        assert_eq!(setup.get("languageBias"), Some(&json!(["French"])));
        ws.send(Message::text(r#"{"sessionId":"one"}"#)).await?;
        assert_eq!(
            ws.next().await.ok_or("no PCM")??.into_data().as_ref(),
            &[0, 0]
        );
        assert_eq!(
            ws.next().await.ok_or("no endStream")??.to_text()?,
            r#"{"type":"endStream"}"#
        );
        for e in [
            json!({"type":"speechStart","turnId":1,"audioProcessedMs":10}),
            json!({"type":"transcript","transcript":"hel"}),
            json!({"type":"speechStart","turnId":2,"audioProcessedMs":600}),
            json!({"type":"speaker","label":"speaker_A"}),
            json!({"type":"speechEnd","turnId":1,"audioProcessedMs":650}),
            json!({"type":"speaker","label":"B"}),
            json!({"type":"speechComplete","turnId":1,"transcript":"hello"}),
            json!({"type":"speechEnd","turnId":2,"audioProcessedMs":1200}),
            json!({"type":"speechComplete","turnId":2,"transcript":"good morning"}),
            json!({"type":"speechComplete","turnId":3,"transcript":"unattributed"}),
            json!({"type":"transcript","final":true,"transcript":""}),
        ] {
            ws.send(Message::text(e.to_string())).await?;
        }
        ws.close(Some(CloseFrame {
            code: CloseCode::Normal,
            reason: "".into(),
        }))
        .await?;
        Ok::<_, ChannelError>(())
    });
    let provider = MetaSttProvider::new(config)?;
    let input = stream::iter([Ok(AudioChunk::new(vec![0, 0].into()))]).boxed();
    let results: Vec<_> = provider
        .transcribe_stream(input, None)
        .try_collect()
        .await?;
    server.await??;
    let finalized: Vec<_> = results.iter().filter(|r| r.is_final).collect();
    assert_eq!(
        finalized.iter().map(|r| r.speaker()).collect::<Vec<_>>(),
        [Some("A"), Some("B"), None]
    );
    let bounds: Vec<_> = finalized
        .iter()
        .flat_map(|r| &r.segments)
        .map(|s| (s.start_ms, s.end_ms))
        .collect();
    assert_eq!(
        bounds,
        [(Some(10), Some(650)), (Some(600), Some(1200)), (None, None)]
    );
    assert!(
        results
            .iter()
            .any(|r| !r.is_final && r.text == "hel" && r.segments.is_empty())
    );
    Ok(())
}
#[tokio::test]
async fn a_batch_upload_carries_the_clip_and_returns_ordered_speaker_segments()
-> Result<(), ChannelError> {
    use axum::{Json, Router, body::Bytes, http::HeaderMap, routing::post};
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let mut config = config();
    config.base_url = format!("http://{}/v1", listener.local_addr()?);
    let api=Router::new().route("/v1/asr/transcribe",post(|headers:HeaderMap, body:Bytes|async move{
        assert_eq!(headers.get("authorization").and_then(|v|v.to_str().ok()),Some("Bearer test-token"));
        assert!(body.windows(4).any(|p|p==b"RIFF"));
        assert!(String::from_utf8_lossy(&body).contains("DIARIZATION"));
        Json(json!({"transcript":"hello there","turns":[{"speaker":"A","transcript":"hello","startMs":0,"endMs":320},{"speaker":"UU","transcript":"there"}]}))
    }));
    let server = tokio::spawn(async move { axum::serve(listener, api).await });
    let result = MetaSttProvider::new(config)?
        .transcribe(SttAudio::Chunk(AudioChunk::new(vec![0; 320].into())), None)
        .await?;
    server.abort();
    assert_eq!(result.text, "hello there");
    assert_eq!(
        result.segments.first().and_then(|s| s.speaker.as_deref()),
        Some("A")
    );
    assert_eq!(
        result.segments.last().and_then(|s| s.speaker.as_deref()),
        None
    );
    Ok(())
}
#[test]
fn language_hints_and_credentials_are_validated() {
    let mut c = config();
    assert!(!format!("{c:?}").contains(&c.api_key));
    c.language_bias = vec!["fr".into()];
    assert!(MetaSttProvider::new(c).is_err());
    assert!(MetaSttProvider::new(MetaSttConfig::new("")).is_err());
}

#[tokio::test]
async fn service_refusal_preserves_the_code_without_exposing_the_message()
-> Result<(), ChannelError> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let mut config = config();
    config.realtime_url = format!("ws://{}/v1/asr/realtime", listener.local_addr()?);
    let server = tokio::spawn(async move {
        let mut ws = accept_async(listener.accept().await?.0).await?;
        ws.next().await.ok_or("missing setup")??;
        ws.send(Message::text(r#"{"type":"error","errorCode":"billing_not_configured","errorType":"billing_error","message":"private"}"#)).await?;
        Ok::<_, ChannelError>(())
    });
    let provider = MetaSttProvider::new(config)?;
    let audio = stream::iter([Ok(AudioChunk::new(vec![0, 0].into()))]).boxed();
    let error = provider
        .transcribe_stream(audio, None)
        .try_collect::<Vec<_>>()
        .await
        .unwrap_err();
    let refusal = roomkit_providers_meta::MetaSttError::from_channel(&error).unwrap();
    assert_eq!(refusal.code.as_deref(), Some("billing_not_configured"));
    assert_eq!(refusal.error_type.as_deref(), Some("billing_error"));
    assert!(!refusal.retryable);
    assert!(!error.to_string().contains("private"));
    server.await??;
    Ok(())
}

#[tokio::test]
async fn microphone_failure_drains_the_last_turn_before_reporting_the_error()
-> Result<(), ChannelError> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let mut config = config();
    config.realtime_url = format!("ws://{}/v1/asr/realtime", listener.local_addr()?);
    let server = tokio::spawn(async move {
        let mut ws = accept_async(listener.accept().await?.0).await?;
        ws.next().await.ok_or("missing setup")??;
        ws.send(Message::text(r#"{"sessionId":"one"}"#)).await?;
        assert!(ws.next().await.ok_or("missing PCM")??.is_binary());
        assert_eq!(
            ws.next().await.ok_or("missing endStream")??.to_text()?,
            r#"{"type":"endStream"}"#
        );
        ws.send(Message::text(
            r#"{"type":"speechComplete","turnId":1,"transcript":"bonjour"}"#,
        ))
        .await?;
        ws.close(Some(CloseFrame {
            code: CloseCode::Normal,
            reason: "".into(),
        }))
        .await?;
        Ok::<_, ChannelError>(())
    });
    let provider = MetaSttProvider::new(config)?;
    let audio = stream::iter([
        Ok(AudioChunk::new(vec![0, 0].into())),
        Err("microphone unplugged".into()),
    ])
    .boxed();
    let mut results = provider.transcribe_stream(audio, None);
    assert_eq!(results.try_next().await?.unwrap().text, "bonjour");
    assert_eq!(
        results.try_next().await.unwrap_err().to_string(),
        "microphone unplugged"
    );
    server.await??;
    Ok(())
}

#[tokio::test]
async fn a_forbidden_upgrade_is_permanent_but_a_rate_limit_can_be_retried()
-> Result<(), ChannelError> {
    use axum::{Router, http::StatusCode};
    for (status, retryable) in [
        (StatusCode::FORBIDDEN, false),
        (StatusCode::TOO_MANY_REQUESTS, true),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let mut config = config();
        config.realtime_url = format!("ws://{}/v1/asr/realtime", listener.local_addr()?);
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                Router::new().fallback(move || async move { status }),
            )
            .await
        });
        let provider = MetaSttProvider::new(config)?;
        let input = stream::iter([Ok(AudioChunk::new(vec![0, 0].into()))]).boxed();
        let error = provider
            .transcribe_stream(input, None)
            .try_next()
            .await
            .unwrap_err();
        let refused = roomkit_providers_meta::MetaSttError::from_channel(&error).unwrap();
        assert_eq!(refused.status_code, Some(status.as_u16()));
        assert_eq!(refused.retryable, retryable);
        server.abort();
    }
    Ok(())
}

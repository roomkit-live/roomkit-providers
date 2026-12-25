//! An image, a second image during the same response, then a follow-up on the same socket.
#![cfg(feature = "live")]
#![expect(
    clippy::unwrap_used,
    reason = "The script pins each successful handshake and callback."
)]
use bytes::Bytes;
use roomkit::{
    model::{ChannelId, ParticipantId, RoomId},
    voice::{VoiceSession, VoiceSessionOptions},
};
use roomkit_providers_client::harness::websocket::{Frame, WebSocketPeer};
use roomkit_providers_openai::realtime::{OpenAIRealtimeProvider, OpenAiRealtimeConfig};
use roomkit_realtime::{
    ConnectOptions, InjectImageOptions, InjectTextOptions, RealtimeVoiceProvider,
};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::{sync::mpsc, time::timeout};

fn session() -> Arc<VoiceSession> {
    Arc::new(VoiceSession::new(
        "test".into(),
        RoomId::new("room").unwrap(),
        ParticipantId::new("user").unwrap(),
        ChannelId::new("voice").unwrap(),
        VoiceSessionOptions::default(),
    ))
}
fn provider(url: &str) -> OpenAIRealtimeProvider {
    let mut config = OpenAiRealtimeConfig::new("offline");
    url.clone_into(&mut config.base_url);
    OpenAIRealtimeProvider::new(config).unwrap()
}
fn item(content: &Value) -> Frame {
    Frame::Client(
        json!({"type":"conversation.item.create","item":{"type":"message","role":"user","content":content}}),
    )
}
async fn script(tail: Vec<Frame>) -> WebSocketPeer {
    let pcm = json!({"type":"audio/pcm","rate":24000});
    let mut setup = vec![
        Frame::Server(json!({"type":"session.created","session":{"id":"remote"}})),
        Frame::Client(
            json!({"type":"session.update","session":{"type":"realtime","output_modalities":["audio"],"audio":{
                "input":{"format":pcm,"transcription":{"model":"gpt-4o-transcribe"},"noise_reduction":{"type":"far_field"},"turn_detection":null},"output":{"format":pcm}
            }}}),
        ),
        Frame::Server(json!({"type":"session.updated"})),
    ];
    setup.extend(tail);
    WebSocketPeer::serving(setup).await
}
async fn image_peer() -> WebSocketPeer {
    let create = || Frame::Client(json!({"type":"response.create"}));
    let png =
        || json!({"type":"input_image","image_url":"data:image/png;base64,AQ==","detail":"low"});
    let jpeg =
        json!({"type":"input_image","image_url":"data:image/jpeg;base64,Ag==","detail":"low"});
    script(vec![
        item(&json!([png()])),
        item(&json!([{"type":"input_text","text":"Describe"},jpeg])),create(),
        item(&json!([png()])),
        Frame::Server(json!({"type":"response.created"})),
        Frame::Server(json!({"type":"response.output_audio_transcript.done","transcript":"I see a dog."})),
        item(&json!([png()])),
        Frame::Server(json!({"type":"response.done","response":{"status":"failed","status_details":{"error":{"code":"capacity","message":"try again"}}}})),
        item(&json!([{"type":"input_text","text":"What colour?"}])),create(),
        Frame::ClientClose(None)
    ]).await
}
#[tokio::test]
async fn png_jpeg_and_follow_up_use_one_conversation() {
    let peer = image_peer().await;
    let p = provider(&peer.url());
    let (txt, mut transcript) = mpsc::unbounded_channel();
    p.on_transcription(Arc::new(move |_, text, _, done| {
        let _sent = txt.send((text, done));
        Box::pin(async { Ok(()) })
    }));
    let (errors, mut reported) = mpsc::unbounded_channel();
    p.on_error(Arc::new(move |_, code, message| {
        let _sent = errors.send((code, message));
    }));
    let (ended, mut ends) = mpsc::unbounded_channel();
    p.on_response_end(Arc::new(move |_| {
        let _sent = ended.send(());
        Box::pin(async { Ok(()) })
    }));
    let s = session();
    p.connect(
        Arc::clone(&s),
        &ConnectOptions {
            input_sample_rate: 24000,
            server_vad: false,
            provider_config: Some(
                [("image_detail".into(), json!("low"))]
                    .into_iter()
                    .collect(),
            ),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert!(!p.full_duplex());
    assert!(p.supports_mid_session_reconfigure());
    p.reconfigure(
        Arc::clone(&s),
        &roomkit_realtime::ReconfigureOptions {
            provider_config: Some(
                [("image_detail".into(), json!("low"))]
                    .into_iter()
                    .collect(),
            ),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let png = Bytes::from_static(&[1]);
    p.inject_image(
        &s,
        png.clone(),
        &InjectImageOptions {
            silent: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    p.inject_image(
        &s,
        Bytes::from_static(&[2]),
        &InjectImageOptions {
            mime_type: "image/jpeg".into(),
            prompt: "Describe".into(),
            silent: false,
        },
    )
    .await
    .unwrap();
    p.inject_image(&s, png.clone(), &InjectImageOptions::default())
        .await
        .unwrap();
    assert_eq!(
        timeout(Duration::from_secs(2), transcript.recv())
            .await
            .unwrap(),
        Some(("I see a dog.".into(), true))
    );
    p.inject_image(&s, png.clone(), &InjectImageOptions::default())
        .await
        .unwrap();
    timeout(Duration::from_secs(2), ends.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        timeout(Duration::from_secs(2), reported.recv())
            .await
            .unwrap(),
        Some(("capacity".into(), "try again".into()))
    );
    p.inject_text(&s, "What colour?", &InjectTextOptions::default())
        .await
        .unwrap();
    p.disconnect(&s).await.unwrap();
    p.inject_image(&s, png, &InjectImageOptions::default())
        .await
        .unwrap();
    peer.finish().await.unwrap();
}

#[tokio::test]
async fn invalid_images_and_detail_fail_before_the_network() {
    let p = provider("ws://127.0.0.1:1");
    let s = session();
    assert!(
        p.inject_image(&s, Bytes::new(), &InjectImageOptions::default())
            .await
            .is_err()
    );
    assert!(
        p.inject_image(
            &s,
            Bytes::from_static(&[1]),
            &InjectImageOptions {
                mime_type: "image/webp".into(),
                ..Default::default()
            }
        )
        .await
        .is_err()
    );
    let error = p
        .connect(
            s,
            &ConnectOptions {
                input_sample_rate: 24000,
                provider_config: Some(
                    [("image_detail".into(), json!("full"))]
                        .into_iter()
                        .collect(),
                ),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert!(error.to_string().contains("image_detail"));
}

#[tokio::test]
async fn external_disconnect_cancels_a_blocked_callback_and_its_subscribers() {
    let peer = script(vec![
        Frame::Server(json!({"type":"response.done"})),
        Frame::ClientClose(None),
    ])
    .await;
    let p = provider(&peer.url());
    let entered = Arc::new(tokio::sync::Notify::new());
    let signal = Arc::clone(&entered);
    p.on_response_end(Arc::new(move |_| {
        signal.notify_one();
        Box::pin(std::future::pending())
    }));
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let next = Arc::clone(&count);
    p.on_response_end(Arc::new(move |_| {
        next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Box::pin(async { Ok(()) })
    }));
    let s = session();
    p.connect(
        Arc::clone(&s),
        &ConnectOptions {
            input_sample_rate: 24000,
            server_vad: false,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    timeout(Duration::from_secs(2), entered.notified())
        .await
        .unwrap();
    timeout(Duration::from_secs(2), p.disconnect(&s))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(count.load(std::sync::atomic::Ordering::Relaxed), 0);
    peer.finish().await.unwrap();
}

#[tokio::test]
async fn a_callback_can_disconnect_its_own_session() {
    let peer = script(vec![
        Frame::Server(json!({"type":"response.done"})),
        Frame::ClientClose(None),
    ])
    .await;
    let p = Arc::new(provider(&peer.url()));
    let weak = Arc::downgrade(&p);
    let (tx, mut rx) = mpsc::unbounded_channel();
    p.on_response_end(Arc::new(move |s| {
        let provider = weak.upgrade().unwrap();
        let tx = tx.clone();
        Box::pin(async move {
            provider.disconnect(&s).await?;
            tx.send(s.state())?;
            Ok(())
        })
    }));
    let s = session();
    p.connect(
        Arc::clone(&s),
        &ConnectOptions {
            input_sample_rate: 24000,
            server_vad: false,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        timeout(Duration::from_secs(2), rx.recv()).await.unwrap(),
        Some(roomkit::voice::VoiceSessionState::Ended)
    );
    peer.finish().await.unwrap();
}

#[tokio::test]
async fn microphone_and_speaker_exchange_pcm_and_an_assistant_line_is_quoted() {
    let line = "A short line";
    let instruction = format!(
        "Say this to the user now, as your next words, then listen: {}",
        roomkit_core::rules::transcript::quoted(line, 2000)
    );
    let peer=script(vec![
        Frame::Client(json!({"type":"input_audio_buffer.append","audio":"AQA="})),
        Frame::Server(json!({"type":"response.output_audio.delta","delta":"AgA="})),
        Frame::Client(json!({"type":"conversation.item.create","item":{"type":"message","role":"system","content":[{"type":"input_text","text":instruction}]}})),
        Frame::ClientClose(None),
    ]).await;
    let p = provider(&peer.url());
    let (audio, mut rx) = mpsc::unbounded_channel();
    p.on_audio(Arc::new(move |_, pcm| {
        let _sent = audio.send(pcm);
        Box::pin(async { Ok(()) })
    }));
    let s = session();
    p.connect(
        Arc::clone(&s),
        &ConnectOptions {
            input_sample_rate: 24000,
            server_vad: false,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    p.send_audio(&s, Bytes::from_static(&[1, 0])).await.unwrap();
    assert_eq!(
        timeout(Duration::from_secs(2), rx.recv()).await.unwrap(),
        Some(Bytes::from_static(&[2, 0]))
    );
    p.inject_text(
        &s,
        line,
        &InjectTextOptions {
            role: "assistant".into(),
            silent: true,
        },
    )
    .await
    .unwrap();
    p.disconnect(&s).await.unwrap();
    peer.finish().await.unwrap();
}

#[tokio::test]
async fn a_panicking_subscriber_releases_its_session() {
    let peer = script(vec![
        Frame::Server(json!({"type":"response.done"})),
        Frame::ClientClose(None),
    ])
    .await;
    let p = provider(&peer.url());
    p.on_response_end(Arc::new(|_| {
        Box::pin(async { panic!("application callback") })
    }));
    let s = session();
    p.connect(
        Arc::clone(&s),
        &ConnectOptions {
            input_sample_rate: 24000,
            server_vad: false,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    timeout(Duration::from_secs(2), async {
        while s.state() != roomkit::voice::VoiceSessionState::Ended {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    p.disconnect(&s).await.unwrap();
    peer.finish().await.unwrap();
}

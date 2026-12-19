use super::{ConnectOptions, HostedReasoning, OpenAILiveProvider, OpenAiLiveConfig};
use roomkit_providers_client::harness::fake::{Fake, Reply};
use roomkit_realtime::{WebRtcOffer, WebRtcOfferOptions};
use serde_json::{Value, json};

const OFFER: &str = "v=0\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=sendrecv\r\n\
m=video 9 UDP/TLS/RTP/SAVPF 97 99\r\na=sendonly\r\na=rtpmap:99 H264/90000\r\n\
m=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\n";

fn provider(fake: &Fake, model: &str) -> OpenAILiveProvider {
    let mut config = OpenAiLiveConfig::hosted("private", HostedReasoning::new("backend"));
    config.model = model.into();
    config.base_url = format!("ws://{}/v1/live/sessions", fake.address);
    OpenAILiveProvider::new(config).unwrap()
}

fn answer(sdp: &str) -> Reply {
    Reply::json(
        201,
        json!({
            "session":{"id":"s","instructions":"confidential"},
            "transport":{"type":"webrtc","sdp":sdp}
        })
        .to_string(),
    )
}

#[tokio::test]
async fn direct_caller_video_uses_one_post_and_no_websocket() {
    let sdp = OFFER.replace("sendonly", "recvonly");
    let fake = Fake::serving(vec![answer(&sdp)]).await;
    let live = provider(&fake, "gpt-live-1.2");
    let offer = WebRtcOffer::new(OFFER, WebRtcOfferOptions { video: true }).unwrap();
    let opts = ConnectOptions {
        voice: Some("senda".into()),
        provider_config: Some(
            [("speech_eagerness".into(), json!("low"))]
                .into_iter()
                .collect(),
        ),
        ..Default::default()
    };
    let result = live.negotiate_webrtc(&offer, &opts).await.unwrap();
    assert_eq!(result.session_id(), "s");
    assert_eq!(result.sdp(), sdp);
    assert!(!format!("{result:?}{offer:?}").contains("rtpmap"));
    let requests = fake.seen();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.method, "POST");
    assert_eq!(request.target, "/v1/live/sessions");
    assert_eq!(request.headers["authorization"], "Bearer private");
    let body: Value = serde_json::from_slice(&request.body).unwrap();
    assert_eq!(body["transport"], json!({"type":"webrtc","sdp":OFFER}));
    assert_eq!(
        body["session"]["audio"],
        json!({"output":{"voice":"senda"}})
    );
    assert_eq!(body["session"]["model"], "gpt-live-1.2");
    assert_eq!(
        body["session"]["delegation"]["responses"]["model"],
        "backend"
    );
    assert_eq!(body["session"]["speech_eagerness"], "low");
    assert!(body.get("type").is_none());
    assert!(!body.to_string().contains("private"));
}

#[tokio::test]
async fn refuses_incompatible_video_and_never_falls_back_to_audio() {
    let fake = Fake::serving(vec![answer(
        &OFFER.replace("sendonly", "recvonly").replace("H264", "VP8"),
    )])
    .await;
    let live = provider(&fake, "gpt-live-1.2");
    let opts = ConnectOptions::default();
    let offer = WebRtcOffer::new(OFFER, WebRtcOfferOptions { video: true }).unwrap();
    assert!(
        provider(&fake, "gpt-live-1.1")
            .negotiate_webrtc(&offer, &opts)
            .await
            .is_err()
    );
    for sdp in [
        OFFER.replace("H264", "VP8"),
        OFFER.replace("rtpmap:99", "rtpmap:98"),
    ] {
        let bad = WebRtcOffer::new(sdp, WebRtcOfferOptions { video: true }).unwrap();
        assert!(live.negotiate_webrtc(&bad, &opts).await.is_err());
    }
    assert!(fake.seen().is_empty());
    assert!(live.negotiate_webrtc(&offer, &opts).await.is_err());
    assert_eq!(fake.seen().len(), 1);
}

#[tokio::test]
async fn refused_signaling_is_never_retried_and_keeps_server_errors_private() {
    let sdp = "v=0\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\nm=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\n";
    let offer = WebRtcOffer::new(sdp, WebRtcOfferOptions::default()).unwrap();
    let fake = Fake::serving(vec![
        Reply::json(500, r#"{"error":{"message":"confidential"}}"#),
        answer(sdp),
    ])
    .await;
    let live = provider(&fake, "gpt-live-1.2");
    let error = live
        .negotiate_webrtc(&offer, &ConnectOptions::default())
        .await
        .unwrap_err();
    assert!(!error.to_string().contains("confidential"));
    assert_eq!(fake.seen().len(), 1);
    let result = live
        .negotiate_webrtc(&offer, &ConnectOptions::default())
        .await
        .unwrap();
    assert_eq!(result.sdp(), sdp);
}

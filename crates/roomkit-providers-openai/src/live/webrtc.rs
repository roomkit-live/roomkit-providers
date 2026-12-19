//! Signaling only. The peer carries the media and consumes data channel events.
use super::{OpenAILiveProvider, Result};
use reqwest::{
    Url,
    header::{AUTHORIZATION, HeaderMap, HeaderValue},
};
use roomkit_providers_client::{Call, Client, Settings, Timeouts};
use roomkit_realtime::{ConnectOptions, WebRtcAnswer, WebRtcOffer};
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(30);

impl OpenAILiveProvider {
    /// Negotiate a direct GPT-Live session with a caller-owned peer (RFC §12.4.3).
    /// Authenticate the caller before authorizing their offer. The peer owns
    /// media, events and hangup. No room or managed tool handler is attached.
    ///
    /// # Errors
    /// Returns an error for unsupported media, a failed POST or a rejected track.
    pub async fn negotiate_webrtc(
        &self,
        offer: &WebRtcOffer,
        options: &ConnectOptions,
    ) -> Result<WebRtcAnswer> {
        if options
            .provider_config
            .as_ref()
            .is_some_and(|c| c.contains_key("codec"))
        {
            return Err("WebRTC negotiates codecs in SDP".into());
        }
        if options
            .tools
            .as_ref()
            .is_some_and(|tools| !tools.is_empty())
        {
            return Err("direct WebRTC has no room tool handler".into());
        }
        if offer.video() {
            if self.config.model != "gpt-live-1.2" {
                return Err("GPT-Live video requires gpt-live-1.2".into());
            }
            require_h264(offer.sdp())?;
        }
        let session = self.config.session(options, None)?;
        let body = serde_json::to_vec(&json!({
            "session":session, "transport":{"type":"webrtc","sdp":offer.sdp()}
        }))?;
        let response = tokio::time::timeout(
            TIMEOUT,
            post(&self.config.base_url, &self.config.api_key, &body),
        )
        .await??;
        let reply: Reply =
            serde_json::from_slice(&response).map_err(|_| "invalid GPT-Live WebRTC answer")?;
        if reply.transport.kind != "webrtc" {
            return Err("unexpected GPT-Live transport".into());
        }
        let answer = offer.accept(reply.session.id, reply.transport.sdp)?;
        if offer.video() {
            require_h264(answer.sdp())?;
        }
        Ok(answer)
    }
}

#[derive(Deserialize)]
struct Reply {
    session: Session,
    transport: Transport,
}
#[derive(Deserialize)]
struct Session {
    id: String,
}
#[derive(Deserialize)]
struct Transport {
    #[serde(rename = "type")]
    kind: String,
    sdp: String,
}

// The first POST starts a billable session. Never follow a redirect or retry.
async fn post(base: &str, key: &str, body: &[u8]) -> Result<Vec<u8>> {
    let mut url = Url::parse(base).map_err(|_| "invalid GPT-Live signaling URL")?;
    let scheme = match url.scheme() {
        "wss" | "https" => "https",
        "ws" | "http" => "http",
        _ => return Err("invalid GPT-Live signaling scheme".into()),
    };
    url.set_scheme(scheme)
        .map_err(|()| "invalid GPT-Live signaling URL")?;
    let mut auth =
        HeaderValue::from_str(&format!("Bearer {key}")).map_err(|_| "invalid GPT-Live API key")?;
    auth.set_sensitive(true);
    let headers = HeaderMap::from_iter([(AUTHORIZATION, auth)]);
    let client = tokio::task::spawn_blocking(|| {
        let mut client = Client::new(Settings {
            timeouts: Timeouts::new(TIMEOUT, TIMEOUT)?,
            max_retries: 0,
            retry: crate::provider::RETRY,
            refused: crate::failure::status,
            tried_again: |_, _| {},
        })?;
        client.read_up_to(1_048_576, 65_536);
        Ok::<_, roomkit_providers_client::Failure>(client)
    })
    .await?
    .map_err(|_| "could not build GPT-Live signaling client")?;
    client
        .send(Call {
            url: &url,
            headers: &headers,
            body: Some(body),
            token: None,
        })
        .await
        .map(|(bytes, _)| bytes)
        .map_err(|_| "GPT-Live WebRTC signaling failed".into())
}

fn require_h264(sdp: &str) -> Result<()> {
    let mut payloads = Vec::new();
    for line in sdp.lines() {
        if let Some(section) = line.strip_prefix("m=") {
            payloads.clear();
            if section.starts_with("video ") {
                payloads.extend(section.split_whitespace().skip(3));
            }
        } else if let Some(mapping) = line.strip_prefix("a=rtpmap:") {
            let mut parts = mapping.split_whitespace();
            if let (Some(id), Some(codec), None) = (parts.next(), parts.next(), parts.next())
                && payloads.contains(&id)
                && codec.eq_ignore_ascii_case("H264/90000")
            {
                return Ok(());
            }
        }
    }
    Err("GPT-Live video requires H.264".into())
}

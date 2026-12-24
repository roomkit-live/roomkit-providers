//! HTTP transport for speech synthesis. Keep request URLs, keys, user text and
//! untrusted response bodies out of errors.
use crate::Audio;
use futures_util::{StreamExt, stream};
use reqwest::{RequestBuilder, Response, Url};
use roomkit::{ChannelError, voice::AudioChunk};
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use std::net::IpAddr;

type Result<T> = std::result::Result<T, ChannelError>;

/// # Errors
/// Only a loopback test service may receive credentials over plain HTTP.
pub fn endpoint(url: &str) -> Result<Url> {
    let parsed = Url::parse(url).map_err(|_| "invalid speech URL")?;
    let local = parsed.host_str().is_some_and(|s| {
        s == "localhost" || s == "[::1]" || s.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
    });
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.fragment().is_some()
        || !(parsed.scheme() == "https" || (local && parsed.scheme() == "http"))
    {
        return Err("speech endpoint requires HTTPS without credentials or fragments".into());
    }
    Ok(parsed)
}

/// A service failure without credentials, URLs, prompt or raw response.
pub fn failure(label: &str, status: Option<u16>, retryable: bool) -> ChannelError {
    let message = status.map_or_else(
        || format!("{label} synthesis failed"),
        |code| format!("{label} request failed (HTTP {code})"),
    );
    Box::new(ProviderError::new(
        message,
        ProviderErrorOptions {
            provider: label.into(),
            status_code: status,
            retryable,
            ..Default::default()
        },
    ))
}

/// # Errors
/// Reports transport failures without the request URL.
pub async fn send(request: RequestBuilder, label: &str) -> Result<Response> {
    request
        .send()
        .await
        .map_err(|e| failure(label, None, e.is_timeout() || e.is_connect()))
}

/// # Errors
/// Preserve the HTTP status of a failed request for retry decisions.
pub fn checked(response: Response, label: &str) -> Result<Response> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    Err(failure(
        label,
        Some(status.as_u16()),
        status.as_u16() == 429 || status.is_server_error(),
    ))
}

/// # Errors
/// Read bounded JSON from a voice catalogue.
pub async fn catalog(request: RequestBuilder, label: &str) -> Result<serde_json::Value> {
    let mut response = checked(send(request, label).await?, label)?;
    let mut bytes = Vec::new();
    while let Some(part) = response
        .chunk()
        .await
        .map_err(|_| failure(label, None, true))?
    {
        if bytes.len().saturating_add(part.len()) > 4 * 1024 * 1024 {
            return Err("oversized voice list".into());
        }
        bytes.extend_from_slice(&part);
    }
    serde_json::from_slice(&bytes).map_err(|_| "invalid voice list".into())
}

/// Yield whole PCM16 samples across arbitrary network boundaries. Discard
/// an incomplete trailing byte, as the SDK does for headerless PCM.
pub fn pcm(response: Response, rate: u32, label: &'static str) -> Audio<'static> {
    stream::try_unfold(
        (response, None),
        move |(mut response, mut carry)| async move {
            while let Some(bytes) = response
                .chunk()
                .await
                .map_err(|_| failure(label, None, true))?
            {
                let mut data = Vec::with_capacity(bytes.len() + 1);
                data.extend(carry.take());
                data.extend_from_slice(&bytes);
                if !data.len().is_multiple_of(2) {
                    carry = data.pop();
                }
                if !data.is_empty() {
                    let chunk = AudioChunk {
                        sample_rate: rate,
                        ..AudioChunk::new(data.into())
                    };
                    return Ok(Some((chunk, (response, carry))));
                }
            }
            Ok(None)
        },
    )
    .boxed()
}

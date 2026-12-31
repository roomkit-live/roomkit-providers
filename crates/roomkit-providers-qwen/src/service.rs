//! Regional addresses, HTTPS requests and failures shared by the speech services.
use crate::Result;
use reqwest::{RequestBuilder, Response, Url};
use roomkit::ChannelError;
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_providers_speech::{remote::Http, synthesis::endpoint};
use serde_json::Value;
use std::{error::Error, time::Duration};

const LIMIT: usize = 16 * 1024 * 1024;

/// The code a Qwen speech service gives for a refusal, such as
/// `InvalidParameter`. It is the source of the [`ProviderError`] the call
/// fails with. The service's free text can repeat the caller's words, so it
/// is dropped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QwenAudioError {
    /// The code, as the service wrote it.
    pub code: String,
}

impl QwenAudioError {
    /// The service's code in a failure of this crate, when it gave one.
    #[must_use]
    pub fn of(error: &ChannelError) -> Option<&Self> {
        error
            .downcast_ref::<ProviderError>()?
            .source()?
            .downcast_ref()
    }
}

impl std::fmt::Display for QwenAudioError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.code)
    }
}
impl Error for QwenAudioError {}

fn failure(
    provider: &str,
    message: &str,
    status_code: Option<u16>,
    retryable: bool,
) -> ProviderError {
    ProviderError::new(
        message,
        ProviderErrorOptions {
            provider: provider.to_owned(),
            status_code,
            retryable,
            ..Default::default()
        },
    )
}

/// The connection failed or ended before the service answered.
pub(crate) fn lost(provider: &str) -> ChannelError {
    failure(provider, "the connection was lost", None, true).into()
}

/// An answer outside the protocol.
pub(crate) fn unreadable(provider: &str) -> ChannelError {
    failure(provider, "the answer could not be read", None, false).into()
}

pub(crate) fn refused(provider: &str, code: &Value, status_code: Option<u16>) -> ChannelError {
    let code = code.as_str().filter(|code| {
        (1..=128).contains(&code.len())
            && code
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    });
    let retryable =
        code.is_some_and(transient) || matches!(status_code, Some(408 | 429 | 500..=599));
    let Some(code) = code else {
        return failure(provider, "the request was refused", status_code, retryable).into();
    };
    let message = format!("the request was refused with {code}");
    failure(provider, &message, status_code, retryable)
        .with_source(QwenAudioError {
            code: code.to_owned(),
        })
        .into()
}

fn transient(code: &str) -> bool {
    [
        "Throttling",
        "InternalError",
        "ServiceUnavailable",
        "ModelUnavailable",
        "ModelServiceFailed",
        "RequestTimeOut",
        "ResponseTimeout",
        "SystemError",
    ]
    .iter()
    .any(|kind| code.starts_with(kind))
        // `InternalError.Algo.InvalidParameter` blames the request.
        && !code.ends_with("InvalidParameter")
}

/// One account in one region.
pub(crate) struct Service {
    provider: &'static str,
    root: Url,
    key: String,
    http: Http,
    connect_timeout: Duration,
}

impl std::fmt::Debug for Service {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Service")
            .field("provider", &self.provider)
            .finish_non_exhaustive()
    }
}

impl Service {
    pub(crate) fn new(
        provider: &'static str,
        key: &str,
        region: &str,
        base_url: Option<&str>,
        connect_timeout_s: f64,
        timeout_s: f64,
    ) -> Result<Self> {
        if region.is_empty()
            || !region
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err("invalid QwenCloud region".into());
        }
        let regional = format!("https://{region}.maas.qwencloudapi.com");
        Ok(Self {
            provider,
            root: endpoint(base_url.unwrap_or(&regional))?,
            key: key.to_owned(),
            http: Http::new("Bearer", key)?.with_timeouts(connect_timeout_s, timeout_s)?,
            connect_timeout: Duration::try_from_secs_f64(connect_timeout_s)?,
        })
    }

    pub(crate) fn authorization(&self) -> String {
        format!("Bearer {}", self.key)
    }

    pub(crate) fn connect_timeout(&self) -> Duration {
        self.connect_timeout
    }

    /// The address of the task protocol.
    pub(crate) fn socket(&self) -> String {
        // `https` becomes `wss`, and `http` of a local peer becomes `ws`.
        self.address("api-ws/v1/inference")
            .replacen("http", "ws", 1)
    }

    fn address(&self, path: &str) -> String {
        format!("{}/{path}", self.root.as_str().trim_end_matches('/'))
    }

    pub(crate) async fn post(&self, path: &str, body: &Value) -> Result<Value> {
        let request = self.http.post(&self.address(path)).await?.json(body);
        self.answer(request).await
    }

    async fn answer(&self, request: RequestBuilder) -> Result<Value> {
        let response = request.send().await.map_err(|_| lost(self.provider))?;
        let status = response.status();
        let body = self.read(response).await?;
        let answer = serde_json::from_slice::<Value>(&body);
        if !status.is_success() {
            let code = answer.ok().and_then(|v| v.get("code").cloned());
            return Err(refused(
                self.provider,
                &code.unwrap_or_default(),
                Some(status.as_u16()),
            ));
        }
        answer.map_err(|_| unreadable(self.provider))
    }

    async fn read(&self, mut response: Response) -> Result<Vec<u8>> {
        let mut body = Vec::new();
        while let Some(part) = response.chunk().await.map_err(|_| lost(self.provider))? {
            if body.len().saturating_add(part.len()) > LIMIT {
                return Err(unreadable(self.provider));
            }
            body.extend_from_slice(&part);
        }
        Ok(body)
    }
}

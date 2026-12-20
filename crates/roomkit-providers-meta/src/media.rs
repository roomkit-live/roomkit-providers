//! Bounded, single-attempt calls to the media endpoints.
use std::{fmt, time::Duration};

use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_providers_client::{
    Call, Client, Exit, Failure, Settings, Timeouts,
    endpoint::{has_user_information, joined},
    retry::{Past, Rule},
    stream::Streamed,
    tried_again,
};

pub(crate) fn invalid(message: &'static str) -> ProviderError {
    ProviderError::new(
        message,
        ProviderErrorOptions {
            provider: "meta".into(),
            before_request: true,
            ..Default::default()
        },
    )
}

pub(crate) fn malformed(message: &'static str) -> ProviderError {
    ProviderError::new(
        message,
        ProviderErrorOptions {
            provider: "meta".into(),
            ..Default::default()
        },
    )
}

pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// A shared connection pool for Muse Video and multimodal Responses.
/// The API base must include the version, for example <https://api.meta.ai/v1>.
pub struct MetaMedia {
    client: Client,
    exit: Exit,
    headers: HeaderMap,
    base: String,
}

impl fmt::Debug for MetaMedia {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MetaMedia").finish_non_exhaustive()
    }
}
impl MetaMedia {
    /// Connect to Meta's hosted service with a two-minute read timeout.
    /// # Errors
    /// Returns a configuration error for an invalid key or client.
    pub fn new(key: String) -> Result<Self, ProviderError> {
        Self::with_endpoint(key, "https://api.meta.ai/v1", Duration::from_secs(120))
    }

    /// Configure a custom API endpoint. Cleartext is permitted only for loopback.
    /// # Errors
    /// Rejects credentials in the URL, invalid keys and invalid timeouts.
    pub fn with_endpoint(
        key: String,
        base: &str,
        timeout: Duration,
    ) -> Result<Self, ProviderError> {
        let url = joined(base, "").map_err(|_| invalid("invalid Meta URL"))?;
        if (url.scheme() != "https" && !super::loopback(&url))
            || has_user_information(&url)
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(invalid(
                "Meta requires HTTPS without credentials, query or fragment",
            ));
        }
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(invalid("invalid Meta API key"));
        }
        let mut auth = HeaderValue::from_str(&format!("Bearer {key}"))
            .map_err(|_| invalid("invalid Meta key"))?;
        auth.set_sensitive(true);
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, auth);
        let settings = Settings {
            timeouts: Timeouts::new(timeout, Duration::from_secs(5))
                .map_err(|_| invalid("invalid timeout"))?,
            max_retries: 0,
            retry: Rule {
                longest_asked: 0.0,
                past_it: Past::Final,
            },
            refused: |status, _| {
                Failure::refused(
                    status,
                    &[],
                    roomkit_providers_client::failure::Stated::default(),
                )
            },
            tried_again: tried_again!("roomkit::providers::meta"),
        };
        let mut client = if super::loopback(&url) {
            Client::direct(settings)
        } else {
            Client::new(settings)
        }
        .map_err(|e| Exit::unbuilt("meta", &e))?;
        client.read_up_to(2 * 1024 * 1024, 8 * 1024 * 1024);
        let exit = client.exit("meta", [key], [], &url);
        Ok(Self {
            client,
            exit,
            headers,
            base: base.into(),
        })
    }

    pub(crate) async fn video(
        &self,
        path: &str,
        body: Option<&[u8]>,
        mp4: bool,
    ) -> Result<Vec<u8>, ProviderError> {
        let url = joined(&self.base, path).map_err(|_| invalid("invalid Meta video URL"))?;
        let mut client = self.client.clone();
        let mut headers = self.headers.clone();
        if mp4 {
            client.read_up_to(256 * 1024 * 1024, 8 * 1024 * 1024);
            headers.insert(ACCEPT, HeaderValue::from_static("video/mp4"));
        }
        let (data, _, response) = client
            .send_headed(Call {
                url: &url,
                headers: &headers,
                body,
                token: None,
            })
            .await
            .map_err(|e| self.exit.leave(&e))?;
        if mp4 {
            let mime = response
                .get(CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.split(';').next());
            if !matches!(mime, Some("video/mp4" | "application/octet-stream"))
                || data.get(4..8) != Some(b"ftyp")
            {
                return Err(malformed("Meta did not return an MP4 file"));
            }
        }
        Ok(data)
    }

    pub(crate) async fn responses(&self, body: &[u8]) -> Result<Streamed, ProviderError> {
        let url =
            joined(&self.base, "/responses").map_err(|_| invalid("invalid Meta Responses URL"))?;
        let mut headers = self.headers.clone();
        headers.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));
        self.client
            .stream(Call {
                url: &url,
                headers: &headers,
                body: Some(body),
                token: None,
            })
            .await
            .map_err(|e| self.exit.leave(&e))
    }

    pub(crate) fn failed(&self, failure: &Failure) -> ProviderError {
        self.exit.leave(failure)
    }
}

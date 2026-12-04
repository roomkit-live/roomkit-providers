//! HTTP transport for TypeSafe's System One endpoint.
use reqwest::{
    Url,
    header::{ACCEPT, AUTHORIZATION, HeaderMap, HeaderValue},
};
use roomkit_ai::classifiers::ClassifierError;
use roomkit_providers_client::{
    Call, Client, Exit, Failure, Settings, Timeouts,
    endpoint::joined,
    failure::{SECRET_MIN, Stated},
    retry::{Past, Rule, http_date_seconds},
};
use serde_json::Value;
use std::{env, fmt, time::Duration};

const RETRY: Rule = Rule {
    longest_asked: 30.0,
    past_it: Past::Longest,
};

/// A reusable TypeSafe connection pool, credential and default model.
pub struct JevClient {
    http: Client,
    endpoint: Url,
    headers: HeaderMap,
    exit: Exit,
    include_error_detail: bool,
    pub(super) model: String,
}

impl fmt::Debug for JevClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JevClient").finish_non_exhaustive()
    }
}

impl JevClient {
    /// Builds a client using the TypeSafe environment defaults for omitted settings.
    ///
    /// # Errors
    /// The key, endpoint, timeout or local HTTP configuration is invalid.
    pub fn new(
        api_key: Option<&str>,
        model: Option<String>,
        timeout: Duration,
    ) -> Result<Self, ClassifierError> {
        let key = api_key
            .map(str::to_owned)
            .or_else(|| env_value("TYPESAFE_API_KEY"))
            .unwrap_or_default();
        let key = key.trim();
        let headers = headers(key)?;
        let base =
            env_value("TYPESAFE_BASE_URL").unwrap_or_else(|| "https://api.typesafe.ai".into());
        let base = roomkit_providers_http::validate_api_base_url(&base)
            .map_err(|_| ClassifierError::new("invalid TYPESAFE_BASE_URL"))?;
        let endpoint = joined(base, "/v1/systemone").map_err(|failure| unbuilt(&failure))?;
        let settings = Settings {
            timeouts: timeouts(timeout)?,
            max_retries: 0,
            retry: RETRY,
            refused,
            tried_again: |_, _| {},
        };
        let http = Client::new(settings).map_err(|failure| unbuilt(&failure))?;
        let exit = http.exit("Jev", [key.to_owned()], [], &endpoint);
        let model = model
            .or_else(|| env_value("TYPESAFE_DEFAULT_MODEL"))
            .unwrap_or_else(|| "jev-latest".into());
        Ok(Self {
            http,
            endpoint,
            headers,
            exit,
            include_error_detail: key.len() >= SECRET_MIN,
            model,
        })
    }

    pub(super) async fn send(&self, body: &[u8]) -> Result<Vec<u8>, ClassifierError> {
        let mut headers = self.headers.clone();
        let started = tokio::time::Instant::now();
        let mut attempt = 0;
        loop {
            let call = Call {
                url: &self.endpoint,
                headers: &headers,
                body: Some(body),
                token: None,
            };
            let (failure, wait) = match self.http.answer(call).await {
                Ok(reply) if (200..300).contains(&reply.status) => return Ok(reply.body),
                Ok(reply) => {
                    // The shared redactor only matches secrets of at least SECRET_MIN characters.
                    let body = if self.include_error_detail {
                        reply.body.as_slice()
                    } else {
                        &[]
                    };
                    let failure = refused(reply.status, body);
                    if !matches!(reply.status, 408 | 429 | 500..=599) {
                        return Err(self.failure(&failure));
                    }
                    (
                        failure,
                        retry_delay(attempt, &reply.headers, self.http.now()),
                    )
                }
                Err(failure) if failure.transport_of().is_some() => {
                    (failure, RETRY.delay(attempt, None, self.http.now()))
                }
                Err(failure) => return Err(self.failure(&failure)),
            };
            if attempt == 2 || started.elapsed().saturating_add(wait) >= Duration::from_secs(30) {
                return Err(self.failure(&failure));
            }
            tokio::time::sleep(wait).await;
            attempt += 1;
            headers.insert("x-typesafe-retry-count", HeaderValue::from(attempt));
        }
    }

    fn failure(&self, failure: &Failure) -> ClassifierError {
        ClassifierError::new(self.exit.leave(failure).to_string())
    }

    #[cfg(test)]
    pub(super) fn point_at(&mut self, address: std::net::SocketAddr) {
        assert!(self.http.pointed_at([&mut self.endpoint], address));
    }
}

fn headers(key: &str) -> Result<HeaderMap, ClassifierError> {
    if key.is_empty() {
        return Err(ClassifierError::new(
            "provide a TypeSafe key or set TYPESAFE_API_KEY",
        ));
    }
    if !key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(ClassifierError::new("invalid TypeSafe API key"));
    }
    let mut bearer = HeaderValue::from_str(&format!("Bearer {key}"))
        .map_err(|_| ClassifierError::new("invalid TypeSafe API key"))?;
    bearer.set_sensitive(true);
    let mut headers = HeaderMap::new();
    headers.insert(AUTHORIZATION, bearer);
    headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
    Ok(headers)
}

fn retry_delay(attempt: u32, headers: &HeaderMap, now: f64) -> Duration {
    // TypeSafe also accepts an explicit zero, asking the client to retry immediately.
    for (name, scale) in [("retry-after-ms", 0.001), ("retry-after", 1.0)] {
        if let Some(value) = headers.get(name).and_then(|v| v.to_str().ok()) {
            let value = value.trim();
            if value.is_empty() {
                return Duration::ZERO;
            }
            if let Ok(seconds) = value.parse::<f64>()
                && let Ok(wait) = Duration::try_from_secs_f64(seconds * scale)
            {
                return wait;
            }
        }
    }
    if let Some(date) = headers
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(http_date_seconds)
    {
        return Duration::try_from_secs_f64((date - now).max(0.0)).unwrap_or(Duration::MAX);
    }
    RETRY.delay(attempt, None, now)
}

fn env_value(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

pub(super) fn timeouts(timeout: Duration) -> Result<Timeouts, ClassifierError> {
    if timeout.is_zero() {
        return Err(ClassifierError::new("timeout must be positive"));
    }
    Timeouts::new(timeout, timeout).map_err(|failure| unbuilt(&failure))
}

fn unbuilt(failure: &Failure) -> ClassifierError {
    ClassifierError::new(Exit::unbuilt("Jev", failure).to_string())
}

fn refused(status: u16, body: &[u8]) -> Failure {
    let json: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let message = [
        &json,
        &json["error"],
        &json["error"]["message"],
        &json["message"],
        &json["detail"],
        &json["detail"]["message"],
    ]
    .into_iter()
    .find_map(Value::as_str)
    .map(str::to_owned)
    .or_else(|| validation_detail(&json["detail"]));
    Failure::refused(
        status,
        body,
        Stated {
            message,
            ..Default::default()
        },
    )
}

fn validation_detail(detail: &Value) -> Option<String> {
    let messages: Vec<_> = detail
        .as_array()?
        .iter()
        .filter_map(|entry| {
            let message = entry.get("msg")?.as_str()?;
            let path = entry
                .get("loc")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|part| part.as_str() != Some("body"))
                .map(|part| {
                    part.as_str()
                        .map_or_else(|| part.to_string(), str::to_owned)
                })
                .collect::<Vec<_>>()
                .join(".");
            Some(if path.is_empty() {
                message.to_owned()
            } else {
                format!("{path}: {message}")
            })
        })
        .collect();
    (!messages.is_empty()).then(|| messages.join("; "))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_past_retry_date_is_immediate_and_an_infinite_hint_uses_backoff() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "retry-after",
            HeaderValue::from_static("Thu, 01 Jan 1970 00:00:00 GMT"),
        );
        assert_eq!(retry_delay(0, &headers, 1.0), Duration::ZERO);
        headers.insert("retry-after", HeaderValue::from_static("inf"));
        assert!(
            (Duration::from_millis(375)..=Duration::from_millis(500))
                .contains(&retry_delay(0, &headers, 1.0))
        );
    }
}

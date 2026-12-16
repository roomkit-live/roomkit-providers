//! A caller-selected System One endpoint with its own optional credential.
use reqwest::{
    Url,
    header::{AUTHORIZATION, HeaderMap, HeaderValue},
};
use roomkit_ai::classifiers::{
    Answers, Classifier, ClassifierError, ClassifierFuture, Questions, SharedState,
};
use roomkit_providers_client::{
    Call, Client, Exit, Failure, Settings, Timeouts,
    decisions::snapshot,
    endpoint::joined,
    failure::{SECRET_MIN, Stated},
    retry::{Past, Rule},
};
use std::{fmt, sync::Mutex, time::Duration};

/// Settings for [`SystemOneClassifier`]. No TypeSafe environment defaults apply.
pub struct SystemOneClassifierOptions {
    /// Bearer token for the selected server, if required.
    pub api_key: Option<String>,
    /// Deadline including retries, ten seconds by default.
    pub timeout: Duration,
}

impl Default for SystemOneClassifierOptions {
    fn default() -> Self {
        Self {
            api_key: None,
            timeout: Duration::from_secs(10),
        }
    }
}

impl fmt::Debug for SystemOneClassifierOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SystemOneClassifierOptions")
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

/// Ask a compatible server at `{base_url}/v1/systemone`.
pub struct SystemOneClassifier {
    client: Mutex<Option<Client>>,
    endpoint: Url,
    model: String,
    headers: HeaderMap,
    timeout: Duration,
    exit: Exit,
}

impl fmt::Debug for SystemOneClassifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SystemOneClassifier")
            .finish_non_exhaustive()
    }
}

impl SystemOneClassifier {
    /// Use an explicit server root and served model. Plain HTTP is limited to loopback.
    ///
    /// # Errors
    /// The URL, model, key, timeout or HTTP client configuration is invalid.
    pub fn new(
        base_url: &str,
        model: &str,
        options: SystemOneClassifierOptions,
    ) -> Result<Self, ClassifierError> {
        let invalid = || ClassifierError::new("invalid System One base URL");
        let base =
            roomkit_providers_http::validate_api_base_url(base_url).map_err(|_| invalid())?;
        let endpoint = joined(base, "/v1/systemone").map_err(|_| invalid())?;
        if model.trim().is_empty() || options.timeout.is_zero() {
            return Err(ClassifierError::new(
                "System One needs a model and a positive timeout",
            ));
        }
        let mut headers = HeaderMap::new();
        let key = options.api_key.filter(|s| !s.is_empty());
        if let Some(key) = &key {
            let mut bearer = HeaderValue::from_str(&format!("Bearer {key}"))
                .map_err(|_| ClassifierError::new("invalid System One key"))?;
            bearer.set_sensitive(true);
            headers.insert(AUTHORIZATION, bearer);
        }
        let timeout = options.timeout;
        let unbuilt = |f: Failure| ClassifierError::new(Exit::unbuilt("System One", &f).message);
        let client = Client::new(Settings {
            timeouts: Timeouts::new(timeout, timeout).map_err(unbuilt)?,
            max_retries: 2,
            retry: Rule {
                longest_asked: 30.0,
                past_it: Past::Longest,
            },
            refused: if key.as_ref().is_some_and(|s| s.len() < SECRET_MIN) {
                |status, _| Failure::refused(status, &[], Stated::default())
            } else {
                refused
            },
            tried_again: |_, _| {},
        })
        .map_err(unbuilt)?;
        let exit = client.exit("System One", key, [], &endpoint);
        Ok(Self {
            client: Mutex::new(Some(client)),
            model: model.into(),
            endpoint,
            headers,
            timeout,
            exit,
        })
    }
}

fn refused(status: u16, body: &[u8]) -> Failure {
    let data = serde_json::from_slice::<serde_json::Value>(body).ok();
    let message = data
        .as_ref()
        .and_then(|v| v.pointer("/error/message")?.as_str())
        .map(str::to_owned);
    Failure::refused(
        status,
        body,
        Stated {
            message,
            ..Default::default()
        },
    )
}

impl Classifier for SystemOneClassifier {
    fn classify<'a>(
        &'a self,
        state: &'a SharedState,
        questions: &'a Questions,
    ) -> ClassifierFuture<'a, Answers> {
        Box::pin(async move {
            let client = self
                .client
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
                .ok_or_else(|| ClassifierError::new("System One classifier is closed"))?;
            let asked = snapshot(questions);
            let body = super::request("System One", &self.model, &state.snapshot(), &asked)?;
            let call = Call {
                url: &self.endpoint,
                headers: &self.headers,
                body: Some(&body),
                token: None,
            };
            let (response, _) = tokio::time::timeout(self.timeout, client.send(call))
                .await
                .map_err(|_| {
                    ClassifierError::new(format!(
                        "no answer within {} s",
                        self.timeout.as_secs_f64()
                    ))
                })?
                .map_err(|e| ClassifierError::new(self.exit.leave(&e).message))?;
            Ok(super::expected_answers("System One", &response, &asked)?)
        })
    }

    fn close(&self) -> ClassifierFuture<'_, ()> {
        Box::pin(async {
            drop(
                self.client
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .take(),
            );
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use roomkit_providers_client::harness::fake::{Fake, Reply};
    use serde_json::{Value, json};

    #[tokio::test]
    async fn a_server_uses_only_its_own_credentials_and_normalizes_scores() {
        let response = json!({"model":"m","usage":{},"answers":{"urgency":{
            "type":"score","score":1,"confidence":0.7,"legend":{"0":"later","1":"soon","2":"now"},
            "probabilities":{"0":0.28,"1":0.32,"2":0.40}
        }}});
        let fake = Fake::serving(vec![Reply::json(200, response.to_string())]).await;
        let mut classifier = SystemOneClassifier::new(
            "https://server.example/api",
            "m",
            SystemOneClassifierOptions::default(),
        )
        .unwrap();
        let client = classifier.client.get_mut().unwrap().as_mut().unwrap();
        assert!(client.pointed_at([&mut classifier.endpoint], fake.address));
        let questions = serde_json::from_value(
            json!({"urgency":{"instructions":"How soon?","levels":["later","soon","now"]}}),
        )
        .unwrap();
        let state = SharedState::new(json!({"text":"urgent"}));
        let answers = classifier.classify(&state, &questions).await.unwrap();
        assert!((answers.score("urgency").unwrap() - 1.12).abs() < 1e-10);
        let seen = fake.seen();
        assert_eq!(seen[0].target, "/api/v1/systemone");
        assert!(!seen[0].headers.contains_key("authorization"));
        assert_eq!(
            serde_json::from_slice::<Value>(&seen[0].body).unwrap()["state"],
            state.snapshot()
        );
        classifier.close().await.unwrap();
        assert!(classifier.classify(&state, &questions).await.is_err());
    }
}

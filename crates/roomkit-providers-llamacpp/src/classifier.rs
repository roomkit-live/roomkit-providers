//! A decision model served by llama.cpp's System One endpoint.
use crate::{LlamaCpp, LlamaCppConfig};
use reqwest::{Url, header::HeaderMap};
use roomkit_ai::{
    AiProvider,
    classifiers::{Answers, Classifier, ClassifierError, ClassifierFuture, Questions, SharedState},
};
use roomkit_providers_client::{
    Call, Client, Failure, Settings, Timeouts,
    failure::Stated,
    retry::{Past, Rule},
};
use std::time::Duration;

/// A local or externally hosted llama.cpp decision model.
pub struct LlamaCppClassifier {
    server: LlamaCpp,
    endpoint: Url,
    http: Client,
    timeout: Duration,
}

impl std::fmt::Debug for LlamaCppClassifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LlamaCppClassifier").finish_non_exhaustive()
    }
}

impl LlamaCppClassifier {
    /// Manage a decision server, downloading its model on first use if needed.
    ///
    /// # Errors
    /// Returns an error for an invalid server or HTTP configuration.
    pub fn new(config: LlamaCppConfig) -> Result<Self, ClassifierError> {
        let timeout = config.timeout;
        let server = LlamaCpp::new(config).map_err(|e| ClassifierError::new(e.to_string()))?;
        Self::from_server(server, timeout)
    }

    /// Connect to an existing model alias under a llama.cpp API base including `/v1`.
    ///
    /// # Errors
    /// Returns an error for an invalid URL, alias or HTTP configuration.
    pub fn connect(base_url: &str, model: &str) -> Result<Self, ClassifierError> {
        Self::from_server(
            LlamaCpp::connect(base_url, model).map_err(|e| ClassifierError::new(e.to_string()))?,
            Duration::from_secs(30),
        )
    }

    fn from_server(server: LlamaCpp, timeout: Duration) -> Result<Self, ClassifierError> {
        let endpoint = roomkit_providers_client::endpoint::joined(&server.base_url(), "/systemone")
            .map_err(|_| ClassifierError::new("invalid llama.cpp decision URL"))?;
        let settings = Settings {
            timeouts: Timeouts::new(timeout, Duration::from_secs(10))
                .map_err(|_| ClassifierError::new("invalid decision timeout"))?,
            max_retries: 0,
            retry: Rule {
                longest_asked: 0.0,
                past_it: Past::Final,
            },
            refused: |status, _| Failure::refused(status, &[], Stated::default()),
            tried_again: |_, _| {},
        };
        let http = Client::direct(settings)
            .map_err(|_| ClassifierError::new("cannot configure decision HTTP client"))?;
        Ok(Self {
            server,
            endpoint,
            http,
            timeout,
        })
    }

    /// Preload the model when the server is managed.
    ///
    /// # Errors
    /// Returns the managed server's startup error.
    pub async fn start(&self) -> Result<(), ClassifierError> {
        self.server
            .start()
            .await
            .map_err(|e| ClassifierError::new(e.to_string()))
    }
}

impl Classifier for LlamaCppClassifier {
    fn classify<'a>(
        &'a self,
        state: &'a SharedState,
        questions: &'a Questions,
    ) -> ClassifierFuture<'a, Answers> {
        Box::pin(async move {
            let asked = roomkit_providers_client::decisions::snapshot(questions);
            let body = roomkit_providers_system_one::request(
                "llama.cpp",
                self.server.model_name(),
                &state.snapshot(),
                &asked,
            )?;
            self.start().await?;
            let headers = HeaderMap::new();
            let call = Call {
                url: &self.endpoint,
                headers: &headers,
                body: Some(&body),
                token: None,
            };
            let reply = tokio::time::timeout(self.timeout, self.http.answer(call))
                .await
                .map_err(|_| ClassifierError::new("llama.cpp decision timed out"))?
                .map_err(|_| ClassifierError::new("llama.cpp decision request failed"))?;
            if !(200..300).contains(&reply.status) {
                return Err(ClassifierError::new(format!(
                    "llama.cpp decision returned HTTP {}",
                    reply.status
                ))
                .into());
            }
            Ok(roomkit_providers_system_one::expected_answers(
                "llama.cpp",
                &reply.body,
                &asked,
            )?)
        })
    }

    fn close(&self) -> ClassifierFuture<'_, ()> {
        Box::pin(async {
            self.server.close().await;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests;

//! TypeSafe's Jev decision model as a RoomKit classifier.

mod client;
use roomkit_providers_system_one as protocol;

use roomkit_ai::classifiers::{
    Answers, Classifier, ClassifierError, ClassifierFuture, Questions, SharedState,
};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

pub use client::JevClient;

/// The keyword arguments of RoomKit's Jev classifier.
#[derive(Debug)]
pub struct JevClassifierOptions {
    /// A model to request on every call. Otherwise the client's default applies.
    pub model: Option<String>,
    /// Deadline for the whole call, including retries. Three seconds by default.
    pub timeout: Duration,
    /// A client owned by the caller. Closing the classifier leaves it usable.
    pub client: Option<Arc<JevClient>>,
}

impl Default for JevClassifierOptions {
    fn default() -> Self {
        Self {
            model: None,
            timeout: Duration::from_secs(3),
            client: None,
        }
    }
}

#[derive(Debug)]
enum ClientHandle {
    Owned(Mutex<Option<Arc<JevClient>>>),
    Shared(Arc<JevClient>),
}

/// Answers all the typed questions about a state in one System One request.
#[derive(Debug)]
pub struct JevClassifier {
    client: ClientHandle,
    model: Option<String>,
    timeout: Duration,
}

impl JevClassifier {
    /// Uses the supplied key or reads `TYPESAFE_API_KEY` when building a client.
    ///
    /// # Errors
    /// A required credential, endpoint, timeout or HTTP client is invalid.
    pub fn new(
        api_key: Option<&str>,
        options: JevClassifierOptions,
    ) -> Result<Self, ClassifierError> {
        client::timeouts(options.timeout)?;
        let client = if let Some(client) = options.client {
            ClientHandle::Shared(client)
        } else {
            let client = JevClient::new(api_key, options.model.clone(), options.timeout)?;
            ClientHandle::Owned(Mutex::new(Some(Arc::new(client))))
        };
        Ok(Self {
            client,
            timeout: options.timeout,
            model: options.model,
        })
    }

    fn client(&self) -> Result<Arc<JevClient>, ClassifierError> {
        match &self.client {
            ClientHandle::Shared(client) => Ok(Arc::clone(client)),
            ClientHandle::Owned(slot) => slot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
                .ok_or_else(|| ClassifierError::new("Jev classifier is closed")),
        }
    }
}

impl Classifier for JevClassifier {
    fn classify<'a>(
        &'a self,
        state: &'a SharedState,
        questions: &'a Questions,
    ) -> ClassifierFuture<'a, Answers> {
        Box::pin(async move {
            let client = self.client()?;
            let model = self
                .model
                .as_deref()
                .filter(|name| !name.is_empty())
                .unwrap_or(&client.model);
            // Both the request and its answer must refer to the same questions across the await.
            let asked = roomkit_providers_client::decisions::snapshot(questions);
            let body = protocol::request("Jev", model, &state.snapshot(), &asked)?;
            let response = tokio::time::timeout(self.timeout, client.send(&body))
                .await
                .map_err(|_| {
                    ClassifierError::new(format!(
                        "no answer within {} s",
                        self.timeout.as_secs_f64()
                    ))
                })??;
            Ok(protocol::answers("Jev", &response, &asked)?)
        })
    }

    fn close(&self) -> ClassifierFuture<'_, ()> {
        Box::pin(async {
            if let ClientHandle::Owned(slot) = &self.client {
                drop(
                    slot.lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .take(),
                );
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests;

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;

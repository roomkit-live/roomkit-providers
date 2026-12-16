//! Shared transport for typed Decisions APIs. Each vendor supplies its own
//! authentication, retry policy, question format and answer decoder.
mod answer;
mod json;
mod llm;

pub use answer::Judgment;
pub use json::json_line;
pub use llm::{LlmClassifier, LlmClassifierOptions};

use crate::{
    Call, Client, Exit, Failure, Timeouts,
    endpoint::joined,
    failure::{SECRET_MIN, past_mark},
};
use reqwest::{
    Url,
    header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue},
};
use roomkit_ai::classifiers::{
    Answers, Classifier, ClassifierError, ClassifierFuture, Question, Questions, SharedState,
};
use serde::Serialize;
use serde_json::Value;
use std::{
    fmt,
    marker::PhantomData,
    sync::{Arc, Mutex},
    time::Duration,
};

/// The vendor-specific parts of a Decisions API.
#[doc(hidden)]
pub trait Api: Send + Sync + fmt::Debug + 'static {
    const NAME: &'static str;
    const MODEL: &'static str;
    const BASE: &'static str;
    fn authorization(key: &str) -> (HeaderName, String);
    fn client(timeouts: Timeouts) -> Result<Client, Failure>;
    fn questions(asked: &Questions) -> Result<Value, ClassifierError>;
    fn answers(
        response: Value,
        asked: &Questions,
        exit: Option<&Exit>,
    ) -> Result<Answers, ClassifierError>;
}

/// Model and deadline for a batch of decisions.
#[derive(Debug)]
pub struct Options<A: Api> {
    /// Model ID on the provider's Decisions API.
    pub model: String,
    /// Deadline for the entire exchange. Defaults to three seconds.
    pub timeout: Duration,
    /// A caller-owned connection pool. Closing the classifier leaves it open.
    pub client: Option<Arc<DecisionClient<A>>>,
}

impl<A: Api> Default for Options<A> {
    fn default() -> Self {
        Self {
            model: A::MODEL.into(),
            timeout: Duration::from_secs(3),
            client: None,
        }
    }
}

/// A reusable connection pool bound to one vendor and credential.
pub struct DecisionClient<A> {
    http: Client,
    endpoint: Url,
    headers: HeaderMap,
    exit: Exit,
    include_detail: bool,
    api: PhantomData<A>,
}

impl<A: Api> fmt::Debug for DecisionClient<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DecisionClient")
            .field("provider", &A::NAME)
            .finish_non_exhaustive()
    }
}

fn timeouts(timeout: Duration) -> Result<Timeouts, ClassifierError> {
    if timeout.is_zero() {
        return Err(ClassifierError::new("timeout must be positive"));
    }
    Timeouts::new(timeout, timeout).map_err(|_| ClassifierError::new("timeout is too long"))
}

impl<A: Api> DecisionClient<A> {
    /// Create a client with a sensitive credential header.
    ///
    /// # Errors
    /// Returns an error for an empty or invalid key, timeout or HTTP configuration.
    pub fn new(api_key: &str, timeout: Duration) -> Result<Self, ClassifierError> {
        let invalid = || ClassifierError::new(format!("invalid {} API key", A::NAME));
        if api_key.is_empty() || !api_key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(invalid());
        }
        let (name, value) = A::authorization(api_key);
        let mut key = HeaderValue::from_str(&value).map_err(|_| invalid())?;
        key.set_sensitive(true);
        let mut headers = HeaderMap::new();
        headers.insert(name, key);
        headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        let unbuilt = |f: Failure| ClassifierError::new(Exit::unbuilt(A::NAME, &f).message);
        let endpoint = joined(A::BASE, "/decisions").map_err(unbuilt)?;
        let http = A::client(timeouts(timeout)?).map_err(unbuilt)?;
        let exit = http.exit(A::NAME, [api_key.to_owned()], [], &endpoint);
        Ok(Self {
            http,
            endpoint,
            headers,
            exit,
            include_detail: api_key.len() >= SECRET_MIN,
            api: PhantomData,
        })
    }

    #[cfg(any(feature = "harness", feature = "replay"))]
    #[doc(hidden)]
    pub fn point_at(&mut self, address: std::net::SocketAddr) -> bool {
        self.http.pointed_at([&mut self.endpoint], address)
    }

    async fn send(&self, body: &[u8], timeout: Duration) -> Result<Value, ClassifierError> {
        let call = Call {
            url: &self.endpoint,
            headers: &self.headers,
            body: Some(body),
            token: None,
        };
        let expired =
            || ClassifierError::new(format!("no answer within {} s", timeout.as_secs_f64()));
        let (reply, _) = tokio::time::timeout(timeout, self.http.send(call))
            .await
            .map_err(|_| expired())?
            .map_err(|failure| {
                if failure.transport_of().is_some_and(|t| t.timed_out) {
                    return expired();
                }
                let error = self.exit.leave(&failure);
                let message = match error.status_code {
                    Some(status) if !self.include_detail => {
                        format!("the Decisions API answered HTTP {status}")
                    }
                    Some(status) if !error.message.contains(&format!("HTTP {status}")) => format!(
                        "the Decisions API answered HTTP {status}: {}",
                        error.message
                    ),
                    _ => error.message,
                };
                ClassifierError::new(message)
            })?;
        serde_json::from_slice(past_mark(&reply))
            .map_err(|_| ClassifierError::new("invalid Decisions API response"))
    }
}

/// Freeze both levels of RoomKit's shared question mappings before awaiting a response.
pub fn snapshot(questions: &Questions) -> Questions {
    questions
        .iter()
        .map(|(name, mut q)| {
            if let Question::Choice(choice) = &mut q {
                choice.options = choice.options.iter().collect();
            }
            (name, q)
        })
        .collect()
}

#[derive(Serialize)]
struct Request<'a, T: ?Sized> {
    model: &'a str,
    input: &'a T,
    questions: Value,
}

#[derive(Debug)]
enum Handle<A: Api> {
    Owned(Mutex<Option<Arc<DecisionClient<A>>>>),
    Shared(Arc<DecisionClient<A>>),
}

/// Answer a batch of RoomKit questions in a single Decisions API request.
#[derive(Debug)]
pub struct DecisionClassifier<A: Api> {
    client: Handle<A>,
    model: String,
    timeout: Duration,
}

impl<A: Api> DecisionClassifier<A> {
    /// Supply an API key or a reusable client in `options`.
    ///
    /// # Errors
    /// The model, key, timeout or HTTP configuration is invalid.
    pub fn new(api_key: Option<&str>, options: Options<A>) -> Result<Self, ClassifierError> {
        if options.model.trim().is_empty() {
            return Err(ClassifierError::new("a decision model is required"));
        }
        let client = if let Some(client) = options.client {
            timeouts(options.timeout)?;
            Handle::Shared(client)
        } else {
            let key = api_key.ok_or_else(|| {
                ClassifierError::new(format!(
                    "{} classifier needs an api_key or a client",
                    A::NAME
                ))
            })?;
            let client = DecisionClient::new(key, options.timeout)?;
            Handle::Owned(Mutex::new(Some(Arc::new(client))))
        };
        Ok(Self {
            client,
            model: options.model,
            timeout: options.timeout,
        })
    }

    /// Score explicit input items in the vendor's native format, including media.
    /// Ordinary arrays passed to [`Classifier::classify`] remain JSON text.
    ///
    /// # Errors
    /// A missing input, invalid question, failed request or incomplete result.
    pub async fn classify_content(
        &self,
        blocks: &[Value],
        questions: &Questions,
    ) -> Result<Answers, ClassifierError> {
        if blocks.is_empty() || blocks.iter().any(|v| !v.is_object()) {
            return Err(ClassifierError::new(
                "expected a nonempty array of content objects",
            ));
        }
        self.decide(blocks, questions).await
    }

    async fn decide(
        &self,
        input: &(impl Serialize + Sync + ?Sized),
        questions: &Questions,
    ) -> Result<Answers, ClassifierError> {
        let client = match &self.client {
            Handle::Shared(client) => Arc::clone(client),
            Handle::Owned(slot) => slot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
                .ok_or_else(|| ClassifierError::new(format!("{} classifier is closed", A::NAME)))?,
        };
        let asked = snapshot(questions);
        let body = serde_json::to_vec(&Request {
            model: &self.model,
            input,
            questions: A::questions(&asked)?,
        })
        .map_err(|_| ClassifierError::new("invalid Decisions API request"))?;
        let response = client.send(&body, self.timeout).await?;
        A::answers(
            response,
            &asked,
            client.include_detail.then_some(&client.exit),
        )
    }
}

impl<A: Api> Classifier for DecisionClassifier<A> {
    fn classify<'a>(
        &'a self,
        state: &'a SharedState,
        questions: &'a Questions,
    ) -> ClassifierFuture<'a, Answers> {
        Box::pin(async move {
            let input = match state.snapshot() {
                Value::String(text) => text,
                structured @ (Value::Array(_)
                | Value::Object(_)
                | Value::Number(_)
                | Value::Null
                | Value::Bool(_)) => json::dumps(&structured),
            };
            Ok(self.decide(&input, questions).await?)
        })
    }

    fn close(&self) -> ClassifierFuture<'_, ()> {
        Box::pin(async {
            if let Handle::Owned(slot) = &self.client {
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

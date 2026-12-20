//! A host's source of bearer tokens, an async callable of Python's, as the
//! `TokenSource` a provider asks before each try of each request.
//!
//! No thread of the bridge runs Python. A provider whose configuration
//! names a source is built with [`PythonTokens`], which asks the call that
//! sends the request: each call that may ask brings its asks
//! ([`PythonTokenAsks`]), made in Python and scoped to the call's work, and
//! Python answers them while the call runs, on the call's own loop. An ask
//! crosses as an awaitable of `next()`, which gives a [`PythonTokenAsk`];
//! Python awaits its source, then gives the token or refuses. A refusal, an
//! ask Python dropped unanswered, and an ask made once the asks are closed
//! each fail the request before anything is sent, as a source's failure
//! does: final, and the key is never sent in a token's place.
//!
//! A token crosses once, as a text Python gives, and is held only on its
//! way to the request: nothing here writes it, and the provider removes it
//! from what it reads of the answer.

use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};

use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;
use pyo3::types::PyString;
use roomkit_providers_client::{TokenError, TokenFuture, TokenSource};
use tokio::sync::Mutex as TaskMutex;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use super::errors::guarded;
use super::fork::{self, Kept};
use super::runtime;

/// Where an ask waits for its token, or for the refusal that fails it.
type Answer = oneshot::Sender<Result<String, TokenError>>;

tokio::task_local! {
    /// The asks of the call whose work is polled: none for a call that
    /// brings none.
    static ASKS: Option<Arc<Asks>>;
}

/// `work`, its asks for a token being `asks`: what [`PythonTokens`] asks
/// while `work` is polled.
pub(crate) fn asking<F: Future>(
    asks: Option<Arc<Asks>>,
    work: F,
) -> impl Future<Output = F::Output> {
    ASKS.scope(asks, work)
}

/// The source of the tokens of a provider whose Python configuration names
/// one: it asks the call that sends the request. A request sent outside a
/// call that brought its asks has no token, and fails before it is sent.
#[derive(Debug)]
pub(crate) struct PythonTokens;

impl TokenSource for PythonTokens {
    fn token(&self) -> TokenFuture<'_> {
        Box::pin(async {
            match ASKS.try_with(Option::clone) {
                Ok(Some(asks)) => asks.ask().await,
                Ok(None) | Err(_) => Err(TokenError::Unavailable),
            }
        })
    }
}

/// The asks of one call, between the request that asks and Python, which
/// answers.
#[derive(Debug)]
pub(crate) struct Asks {
    sender: UnboundedSender<Answer>,
    receiver: TaskMutex<UnboundedReceiver<Answer>>,
    /// Cancelled when Python closes the asks, or no longer holds them: an
    /// ask then fails at once, and one under way fails too.
    pub(crate) closed: CancellationToken,
    pub(crate) http: crate::transport::Requests,
}

pub(crate) fn current() -> Option<Arc<Asks>> {
    ASKS.try_with(Option::clone).ok().flatten()
}

impl Asks {
    fn new() -> Self {
        let (sender, receiver) = mpsc::unbounded_channel();
        Self {
            sender,
            receiver: TaskMutex::new(receiver),
            closed: CancellationToken::new(),
            http: crate::transport::Requests::new(),
        }
    }

    /// The token Python gives for one try, or the failure of a source that
    /// gave none.
    async fn ask(&self) -> Result<String, TokenError> {
        let (answer, answered) = oneshot::channel();
        if self.closed.is_cancelled() || self.sender.send(answer).is_err() {
            return Err(TokenError::Unavailable);
        }
        match self.closed.run_until_cancelled(answered).await {
            Some(Ok(given)) => given,
            // Dropped unanswered, or closed meanwhile.
            Some(Err(_)) | None => Err(TokenError::Unavailable),
        }
    }
}

/// The asks of one call for a token, as Python holds them: made before the
/// call, handed to it, and answered while it runs.
#[pyclass(name = "_TokenAsks", frozen, module = "roomkit_providers._native")]
pub(crate) struct PythonTokenAsks {
    asks: Kept<Arc<Asks>>,
    label: String,
}

impl std::fmt::Debug for PythonTokenAsks {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PythonTokenAsks")
            .finish_non_exhaustive()
    }
}

impl Drop for PythonTokenAsks {
    /// Asks Python no longer holds are closed: none waits for an answer. A
    /// forked child closes nothing: the asks are its parent's.
    fn drop(&mut self) {
        if !fork::is_forked()
            && let Some(asks) = self.asks.get()
        {
            asks.closed.cancel();
        }
    }
}

impl PythonTokenAsks {
    /// The asks, for the call they are handed to.
    pub(crate) fn held(&self) -> PyResult<Arc<Asks>> {
        let held = self.asks.get().map(Arc::clone);
        held.ok_or_else(|| PyRuntimeError::new_err("the token asks were released"))
    }
}

#[pymethods]
impl PythonTokenAsks {
    /// The asks of a call to the provider labelled `label`, which a failure
    /// of the bridge names.
    #[new]
    fn new(label: String) -> PyResult<Self> {
        fork::ensure_unforked()?;
        Ok(Self {
            asks: Kept::new(Arc::new(Asks::new())),
            label,
        })
    }

    /// The next ask of the call, once it comes, or None once the asks are
    /// closed.
    fn next<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        fork::ensure_unforked()?;
        guarded(py, &self.label, || {
            let asks = self.held()?;
            runtime::call(py, &self.label, async move {
                let mut receiver = asks.receiver.lock().await;
                let asked = asks.closed.run_until_cancelled(receiver.recv()).await;
                Ok(asked.flatten().map(|answer| PythonTokenAsk {
                    answer: Kept::new(Mutex::new(Some(answer))),
                }))
            })
        })
    }

    /// The next HTTP request of this call, independent of credential requests.
    fn next_http<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        fork::ensure_unforked()?;
        let asks = self.held()?;
        runtime::call(py, &self.label, async move {
            Ok(asks
                .closed
                .run_until_cancelled(asks.http.next())
                .await
                .flatten())
        })
    }

    /// Closes the asks: one under way fails, and any later one fails at
    /// once.
    fn close(&self) {
        if let Some(asks) = self.asks.get() {
            asks.closed.cancel();
        }
    }
}

/// One ask for a token, answered once: with a token, or refused. One
/// dropped unanswered is refused.
#[pyclass(name = "_TokenAsk", frozen, module = "roomkit_providers._native")]
pub(crate) struct PythonTokenAsk {
    answer: Kept<Mutex<Option<Answer>>>,
}

impl std::fmt::Debug for PythonTokenAsk {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PythonTokenAsk")
            .finish_non_exhaustive()
    }
}

impl PythonTokenAsk {
    /// Answers the ask with `given`, once: a later answer changes nothing.
    fn answer(&self, given: Result<String, TokenError>) {
        let answer = self
            .answer
            .get()
            .and_then(|answer| answer.lock().unwrap_or_else(PoisonError::into_inner).take());
        if let Some(answer) = answer {
            // A request dropped meanwhile waits for nothing.
            drop(answer.send(given));
        }
    }
}

#[pymethods]
impl PythonTokenAsk {
    /// Answers with what the source returned, when it is a token: a text
    /// that is not empty. Anything else refuses the ask. Whether it was a
    /// token.
    fn give(&self, returned: &Bound<'_, PyAny>) -> bool {
        let token = if returned.is_instance_of::<PyString>() {
            returned
                .extract::<String>()
                .ok()
                .filter(|token| !token.is_empty())
        } else {
            None
        };
        let given = token.is_some();
        self.answer(token.ok_or(TokenError::Unavailable));
        given
    }

    /// Refuses the ask: the request fails before it is sent.
    fn refuse(&self) {
        self.answer(Err(TokenError::Unavailable));
    }
}

pub(crate) fn install(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_class::<PythonTokenAsks>()?;
    module.add_class::<PythonTokenAsk>()
}

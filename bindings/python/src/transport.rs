//! HTTP exchanges are scoped to one native call. Python owns the connection
//! and awaits the transport on that call's loop. Only bytes cross the bridge.

use std::fmt;
use std::sync::{Mutex, PoisonError};

use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use roomkit_providers_client::{HttpTransport, HttpTransportError, HttpTransportFuture};
use tokio::sync::{Mutex as TaskMutex, mpsc, oneshot};

use crate::fork::{self, Kept};
use crate::{runtime, tokens};

type Reply = Result<reqwest::Response, HttpTransportError>;
type Chunk = Result<Vec<u8>, std::io::Error>;
type Parts = (String, String, Vec<(String, Vec<u8>)>, Vec<u8>);

/// The Python host replaces HTTP dispatch, never the provider's wire logic.
#[derive(Debug)]
pub(crate) struct PythonTransport;

impl HttpTransport for PythonTransport {
    fn send(&self, _: reqwest::Client, request: reqwest::Request) -> HttpTransportFuture<'_> {
        Box::pin(async move {
            let asks = tokens::current().ok_or(HttpTransportError::Refused)?;
            let (reply, receive) = oneshot::channel();
            let exchange = Exchange {
                request: Kept::new(request),
                reply: Kept::new(Mutex::new(Some(reply))),
            };
            asks.http
                .outgoing
                .send(exchange)
                .map_err(|_| HttpTransportError::Refused)?;
            asks.closed
                .run_until_cancelled(receive)
                .await
                .and_then(Result::ok)
                .unwrap_or(Err(HttpTransportError::Refused))
        })
    }
}

#[derive(Debug)]
pub(crate) struct Requests {
    outgoing: mpsc::UnboundedSender<Exchange>,
    incoming: TaskMutex<mpsc::UnboundedReceiver<Exchange>>,
}

impl Requests {
    pub(crate) fn new() -> Self {
        let (outgoing, incoming) = mpsc::unbounded_channel();
        Self {
            outgoing,
            incoming: TaskMutex::new(incoming),
        }
    }

    pub(crate) async fn next(&self) -> Option<Exchange> {
        self.incoming.lock().await.recv().await
    }
}

#[pyclass(name = "_HttpRequest", frozen, module = "roomkit_providers._native")]
pub(crate) struct Exchange {
    request: Kept<reqwest::Request>,
    reply: Kept<Mutex<Option<oneshot::Sender<Reply>>>>,
}

impl fmt::Debug for Exchange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Exchange").finish_non_exhaustive()
    }
}

impl Exchange {
    fn answer(&self, response: Reply) -> PyResult<()> {
        fork::ensure_unforked()?;
        let sender = self
            .reply
            .get()
            .and_then(|reply| reply.lock().unwrap_or_else(PoisonError::into_inner).take())
            .ok_or_else(|| PyRuntimeError::new_err("exchange already answered"))?;
        drop(sender.send(response));
        Ok(())
    }
}

#[pymethods]
impl Exchange {
    fn parts(&self) -> PyResult<Parts> {
        fork::ensure_unforked()?;
        let request = self
            .request
            .get()
            .ok_or_else(|| PyRuntimeError::new_err("released request"))?;
        let headers = request
            .headers()
            .iter()
            .map(|(name, value)| (name.as_str().to_owned(), value.as_bytes().to_vec()))
            .collect();
        let body = match request.body() {
            None => Vec::new(),
            Some(body) => body
                .as_bytes()
                .ok_or_else(|| PyValueError::new_err("streaming upload is unsupported"))?
                .to_vec(),
        };
        Ok((
            request.method().to_string(),
            request.url().to_string(),
            headers,
            body,
        ))
    }

    #[pyo3(signature=(refused, unsent=false, timed_out=false))]
    fn fail(&self, refused: bool, unsent: bool, timed_out: bool) -> PyResult<()> {
        self.answer(Err(if refused {
            HttpTransportError::Refused
        } else if timed_out {
            HttpTransportError::TimedOut { unsent }
        } else if unsent {
            HttpTransportError::NotSent
        } else {
            HttpTransportError::Unavailable
        }))
    }

    fn respond(&self, status: u16, headers: Vec<(Vec<u8>, Vec<u8>)>) -> PyResult<Writer> {
        let mut response = http::Response::builder().status(status);
        for (name, value) in headers {
            response = response.header(name, value);
        }
        // Keep at most one chunk ahead of the consumer, even for a slow stream.
        let (sender, receiver) = mpsc::channel::<Chunk>(1);
        let stream = futures_util::stream::unfold(receiver, |mut rx| async move {
            rx.recv().await.map(|chunk| (chunk, rx))
        });
        let response = response
            .body(reqwest::Body::wrap_stream(stream))
            .map_err(|_| PyValueError::new_err("invalid HTTP response head"))?;
        self.answer(Ok(response.into()))?;
        Ok(Writer {
            sender: Kept::new(sender),
        })
    }
}

#[pyclass(name = "_HttpBody", frozen, module = "roomkit_providers._native")]
#[derive(Debug)]
struct Writer {
    sender: Kept<mpsc::Sender<Chunk>>,
}

#[pymethods]
impl Writer {
    /// Hands `chunk` on, or, for None, the failure that cut the body: its
    /// timeout when `timed_out`.
    #[pyo3(signature=(chunk, timed_out=false))]
    fn write<'py>(
        &self,
        py: Python<'py>,
        chunk: Option<Vec<u8>>,
        timed_out: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        fork::ensure_unforked()?;
        let sender = self
            .sender
            .get()
            .cloned()
            .ok_or_else(|| PyRuntimeError::new_err("released response"))?;
        runtime::call(py, "transport", async move {
            // The client reads a timeout off the error's kind.
            let cut = if timed_out {
                std::io::ErrorKind::TimedOut
            } else {
                std::io::ErrorKind::Other
            };
            let data = chunk.ok_or_else(|| std::io::Error::new(cut, "response stream interrupted"));
            Ok(sender.send(data).await.is_ok())
        })
    }
}

pub(crate) fn install(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_class::<Exchange>()?;
    module.add_class::<Writer>()
}

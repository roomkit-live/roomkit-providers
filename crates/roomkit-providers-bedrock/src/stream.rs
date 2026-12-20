//! Bedrock's HTTP/2 event stream. The SDK signs the request and each payload.
use crate::{MODEL, Result};
use aws_sdk_bedrockruntime::{
    Client,
    config::{
        ConfigBag, Intercept, RuntimeComponents,
        interceptors::BeforeDeserializationInterceptorContextRef,
    },
    error::{BoxError, ProvideErrorMetadata},
    operation::invoke_model_with_bidirectional_stream::InvokeModelWithBidirectionalStreamOutput as Output,
    primitives::Blob,
    types::{BidirectionalInputPayloadPart, InvokeModelWithBidirectionalStreamInput as Input},
};
use futures_util::{StreamExt, future::BoxFuture, stream};
use roomkit_providers_client::realtime::{Incoming, Transport};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use tokio::sync::{Notify, mpsc};

// The SDK's send() waits for the first body event. Sonic may wait for the
// microphone before producing it. Release connect() on successful HTTP headers.
#[derive(Debug)]
struct Accepted(Arc<Notify>);

impl Intercept for Accepted {
    fn name(&self) -> &'static str {
        "SonicAccepted"
    }

    fn read_before_deserialization(
        &self,
        context: &BeforeDeserializationInterceptorContextRef<'_>,
        _: &RuntimeComponents,
        _: &mut ConfigBag,
    ) -> std::result::Result<(), BoxError> {
        if context.response().status().is_success() {
            self.0.notify_one();
        }
        Ok(())
    }
}

enum Response {
    Opening(BoxFuture<'static, Result<Output>>),
    Live(Box<Output>),
}

pub(crate) struct Wire {
    input: Option<mpsc::Sender<Value>>,
    response: Response,
}

// Do not propagate service messages, request bodies or transport diagnostics
// containing authentication headers to application callbacks.
fn failure(code: Option<&str>) -> roomkit::ChannelError {
    match code {
        Some("AccessDeniedException") => "Bedrock denied access to Nova Sonic",
        Some("ValidationException") => "Bedrock rejected the Nova Sonic request",
        Some("ThrottlingException") => "Bedrock throttled the Nova Sonic request",
        Some("ModelTimeoutException") => "Nova Sonic timed out",
        Some("ServiceUnavailableException") => "Bedrock is unavailable",
        _ => "Bedrock bidirectional stream failed",
    }
    .into()
}

pub(crate) async fn open(
    config: aws_sdk_bedrockruntime::Config,
    setup: Vec<Value>,
) -> Result<Wire> {
    let client = Client::from_conf(config);
    let (tx, rx) = mpsc::channel(32);
    let events = stream::iter(setup)
        .chain(stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|frame| (frame, rx))
        }))
        // The SDK polls again after signing the empty terminal frame.
        .fuse()
        .map(|frame| {
            Ok(Input::Chunk(
                BidirectionalInputPayloadPart::builder()
                    .bytes(Blob::new(frame.to_string().into_bytes()))
                    .build(),
            ))
        });
    let accepted = Arc::new(Notify::new());
    let interceptor = Accepted(Arc::clone(&accepted));
    let mut request = Box::pin(async move {
        client
            .invoke_model_with_bidirectional_stream()
            .model_id(MODEL)
            .body(events.into())
            .customize()
            .interceptor(interceptor)
            .send()
            .await
            .map_err(|e| failure(e.as_service_error().and_then(ProvideErrorMetadata::code)))
    });
    let response = tokio::select! {
        result = &mut request => Response::Live(Box::new(result?)),
        () = accepted.notified() => Response::Opening(request),
    };
    Ok(Wire {
        input: Some(tx),
        response,
    })
}

impl Transport for Wire {
    type Frame = Value;

    async fn read(&mut self) -> Result<Incoming<Value>> {
        if let Response::Opening(request) = &mut self.response {
            self.response = Response::Live(Box::new(request.await?));
        }
        let Response::Live(output) = &mut self.response else {
            return Err("missing Sonic response".into());
        };
        receive(output).await
    }

    async fn send_json(&mut self, value: &Value) -> Result<()> {
        let input = self.input.as_ref().ok_or("closed Sonic input")?;
        tokio::time::timeout(Duration::from_secs(5), input.send(value.clone()))
            .await
            .map_err(|_| "Sonic input stalled")?
            .map_err(|_| "closed Sonic input".into())
    }

    async fn shutdown(&mut self) {
        self.input.take();
    }
}

async fn receive(output: &mut Output) -> Result<Incoming<Value>> {
    let Some(event) = output
        .body
        .recv()
        .await
        .map_err(|e| failure(e.as_service_error().and_then(ProvideErrorMetadata::code)))?
    else {
        return Ok(Incoming::Closed(None));
    };
    let payload = event
        .as_chunk()
        .ok()
        .and_then(|part| part.bytes())
        .ok_or("missing Sonic payload")?;
    Ok(Incoming::Frame(
        serde_json::from_slice(payload.as_ref()).map_err(|_| "invalid Sonic event")?,
    ))
}

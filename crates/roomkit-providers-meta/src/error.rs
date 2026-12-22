//! Structured service refusals. Raw response bodies may contain private transcript text.
use roomkit::ChannelError;
use serde_json::Value;
use std::{fmt, io};

/// A refusal from the Meta speech API.
#[derive(Clone, Debug)]
pub struct MetaSttError {
    /// Meta error code, or WebSocket close code.
    pub code: Option<String>,
    /// Meta error category when supplied.
    pub error_type: Option<String>,
    /// HTTP response status, when applicable.
    pub status_code: Option<u16>,
    /// Whether the same request may succeed after reconnecting.
    pub retryable: bool,
    context: &'static str,
}
impl fmt::Display for MetaSttError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.context)?;
        if let Some(code) = &self.code {
            write!(f, " ({code})")?;
        }
        if let Some(status) = self.status_code {
            write!(f, " (HTTP {status})")?;
        }
        Ok(())
    }
}
impl std::error::Error for MetaSttError {}
impl MetaSttError {
    /// Inspect a RoomKit channel error returned for a Meta service refusal.
    #[must_use]
    pub fn from_channel(error: &ChannelError) -> Option<&Self> {
        error.downcast_ref::<io::Error>()?.get_ref()?.downcast_ref()
    }
    // Even a short, well-formed service code can echo the bearer token.
    pub(super) fn without_key(mut error: ChannelError, key: &str) -> ChannelError {
        if let Some(cause) = error
            .downcast_mut::<io::Error>()
            .and_then(io::Error::get_mut)
            .and_then(|inner| inner.downcast_mut::<Self>())
        {
            for field in [&mut cause.code, &mut cause.error_type] {
                if field.as_ref().is_some_and(|text| text.contains(key)) {
                    *field = None;
                }
            }
        }
        error
    }
    pub(super) fn upgrade(error: ChannelError) -> ChannelError {
        if let Some(refused) =
            error.downcast_ref::<roomkit_providers_client::realtime::UpgradeRefusal>()
        {
            return Self::response(
                "Meta refused the WebSocket connection",
                &Value::Null,
                Some(refused.status.as_u16()),
            );
        }
        error
    }
    fn boxed(self) -> ChannelError {
        let kind = if self.retryable {
            io::ErrorKind::ConnectionReset
        } else {
            io::ErrorKind::PermissionDenied
        };
        io::Error::new(kind, self).into()
    }
    pub(super) fn response(
        context: &'static str,
        msg: &Value,
        status: Option<u16>,
    ) -> ChannelError {
        let fields = msg.get("error").filter(|e| e.is_object()).unwrap_or(msg);
        let code = identifier(fields.get("errorCode").or_else(|| fields.get("code")));
        let error_type = identifier(fields.get("errorType").or_else(|| {
            fields
                .get("type")
                .filter(|_| fields.get("errorCode").is_none() && fields.get("code").is_some())
        }));
        Self {
            context,
            code,
            error_type,
            status_code: status,
            retryable: status.is_some_and(|s| s == 429 || s >= 500),
        }
        .boxed()
    }
    pub(super) fn disconnected() -> ChannelError {
        Self {
            context: "Meta STT disconnected without a normal close",
            code: None,
            error_type: None,
            status_code: None,
            retryable: true,
        }
        .boxed()
    }
    pub(super) fn closed(code: u16) -> ChannelError {
        Self {
            context: "Meta closed the transcription stream",
            code: Some(code.to_string()),
            error_type: None,
            status_code: None,
            retryable: matches!(code, 1011 | 1013),
        }
        .boxed()
    }
}
fn identifier(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::Number(n) => Some(n.to_string()),
        Value::String(s)
            if !s.is_empty()
                && s.len() <= 64
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')) =>
        {
            Some(s.clone())
        }
        Value::Null | Value::Bool(_) | Value::String(_) | Value::Array(_) | Value::Object(_) => {
            None
        }
    }
}

//! Shared bidirectional transport and lifecycle for realtime voice providers.
mod callbacks;
mod protocol;
mod recovery;
mod sessions;
mod socket;
mod transport;

pub use callbacks::{Callbacks, Event, IN_CALLBACK, InputPreviewCallback};
pub use protocol::{Protocol, update_session};
pub use recovery::Reopening;
use roomkit_realtime::RealtimeToolArguments;
use serde_json::Value;
pub use sessions::{Connection, Sessions};
pub use socket::{
    Socket, UpgradeRefusal, dial, dial_with_header, dial_with_headers, dial_with_protocol, send,
    websocket_url,
};
pub use transport::{Incoming, PreparedSocket, Transport};
// Limit both the live command channel and the commands awaiting a new socket.
const COMMAND_CAPACITY: usize = 64;

type Result<T> = std::result::Result<T, roomkit::ChannelError>;
fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A refused tool output can also invalidate other calls in the same response.
/// Bindings must retire these IDs before returning control to a caller that
/// might submit another result before its event loop processes cancellation.
#[derive(Debug)]
pub struct ToolRoundRefusal {
    /// Service error code without any user-supplied message or tool data.
    pub code: String,
    /// Calls still unanswered when the service refused the output.
    pub cancelled: Vec<String>,
}
impl std::fmt::Display for ToolRoundRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Tool output refused ({})", self.code)
    }
}
impl std::error::Error for ToolRoundRefusal {}

/// Read the arguments and completion status of a Realtime function item.
pub fn function_arguments(item: &Value) -> RealtimeToolArguments {
    let raw = &item["arguments"];
    let cut = item["status"] == "incomplete";
    if roomkit_ai::unreadable_arguments(raw) {
        let text = raw.as_str().map_or_else(|| raw.to_string(), str::to_owned);
        return if cut {
            RealtimeToolArguments::Cut(text)
        } else {
            RealtimeToolArguments::Text(text)
        };
    }
    if cut
        && raw
            .as_str()
            .is_none_or(roomkit_core::rules::transcript::is_blank)
    {
        return RealtimeToolArguments::Cut(String::new());
    }
    RealtimeToolArguments::Object(
        raw.as_object()
            .cloned()
            .unwrap_or_else(|| roomkit_ai::tool_arguments(raw.as_str().unwrap_or_default())),
    )
}

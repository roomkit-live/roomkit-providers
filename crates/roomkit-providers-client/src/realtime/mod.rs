//! Shared WebSocket transport and lifecycle for realtime voice providers.
mod callbacks;
mod recovery;
mod sessions;
mod socket;

pub use callbacks::{Callbacks, Event, IN_CALLBACK, InputPreviewCallback};
pub use recovery::Reopening;
pub use sessions::{Connection, Protocol, Sessions, send};
pub use socket::{Socket, UpgradeRefusal, dial, dial_with_header, websocket_url};
type Result<T> = std::result::Result<T, roomkit::ChannelError>;
fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

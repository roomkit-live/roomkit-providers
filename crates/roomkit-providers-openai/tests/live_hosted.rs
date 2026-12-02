//! GPT-Live provider tests against the local WebSocket peer.
#[cfg(all(test, feature = "live"))]
#[path = "live_hosted/mod.rs"]
mod hosted;

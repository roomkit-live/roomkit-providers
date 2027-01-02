use super::{Active, Worker};
use crate::lock;
use std::sync::Arc;

impl Worker {
    fn call_failure(&self, active: &Active) -> Option<&'static str> {
        if active.refresh_expired() {
            return Some("sip_ack_timeout");
        }
        let options = &self.endpoint.options;
        let call = self.rtp.call(&active.session)?;
        let last = *lock(&call.transport.last_media);
        let (start, timeout, reason) = match last {
            Some(time) => (time, options.rtp_inactivity_timeout, "media_lost"),
            None => (
                active.established,
                options.rtp_establishment_timeout,
                "media_not_established",
            ),
        };
        (!timeout.is_zero() && start.elapsed() >= timeout).then_some(reason)
    }

    pub(super) async fn expire_calls(&mut self) {
        let expired: Vec<_> = self
            .active
            .values()
            .filter_map(|active| {
                self.call_failure(active)
                    .map(|reason| (Arc::clone(&active.session), reason))
            })
            .collect();
        for (session, reason) in expired {
            lock(&session.metadata).insert("disconnect_reason".into(), reason.into());
            if self.hangup(&session, None).await.is_err() {
                tracing::debug!("Failed to send BYE after call timeout");
            }
            for callback in self.events.disconnected.snapshot() {
                callback(Arc::clone(&session));
            }
        }
    }
}

//! Keep draining SDK events while application callbacks are waiting.
use super::{events::View, lock, session::Session};
use livekit::prelude::RoomEvent as Event;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use tokio::sync::mpsc::{self, UnboundedReceiver, error::TrySendError};

const MAX_EVENTS: usize = 512;
type Notice = (&'static str, Event);

// Count the event in progress until its callbacks return. Never include
// credentials, identities or media in a discontinuity report.
#[derive(Default)]
pub(super) struct Backlog(Mutex<BTreeMap<&'static str, usize>>);

impl Backlog {
    fn queue(&self, send: &mpsc::Sender<Notice>, event: Event) -> Result<(), String> {
        let Some(name) = notification(&event) else {
            return Ok(());
        };
        let mut counts = lock(&self.0);
        let result = send.try_send((name, event));
        if matches!(
            &result,
            Err(TrySendError::Full((
                _,
                Event::ActiveSpeakersChanged { .. } | Event::ConnectionQualityChanged { .. }
            )))
        ) {
            return Ok(());
        }
        // Include the arrival that overflowed the queue.
        *counts.entry(name).or_default() += 1;
        result.map_err(|_| "LiveKit conference event queue unavailable".into())
    }

    fn delivered(&self, name: &'static str) {
        if let Some(n) = lock(&self.0).get_mut(name) {
            *n -= 1;
        }
    }

    pub(super) fn report(&self, reason: String) -> String {
        let counts = lock(&self.0);
        let total = counts.values().sum::<usize>();
        if total == 0 {
            return reason;
        }
        let kinds = counts
            .iter()
            .filter(|(_, n)| **n > 0)
            .map(|(name, n)| format!("{name}={n}"))
            .collect::<Vec<_>>()
            .join(", ");
        format!("{reason}. Discarded {total} undelivered events ({kinds})")
    }
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "Only queue conference notifications"
)]
fn notification(event: &Event) -> Option<&'static str> {
    Some(match event {
        Event::Connected { .. } => "Connected",
        Event::ParticipantConnected(_) => "ParticipantConnected",
        Event::ParticipantDisconnected(_) => "ParticipantDisconnected",
        Event::TrackPublished { .. } => "TrackPublished",
        Event::TrackUnpublished { .. } => "TrackUnpublished",
        Event::TrackMuted { .. } => "TrackMuted",
        Event::TrackUnmuted { .. } => "TrackUnmuted",
        Event::TrackSubscribed { .. } => "TrackSubscribed",
        Event::TrackUnsubscribed { .. } => "TrackUnsubscribed",
        Event::TrackSubscriptionFailed { .. } => "TrackSubscriptionFailed",
        Event::ActiveSpeakersChanged { .. } => "ActiveSpeakersChanged",
        Event::ConnectionQualityChanged { .. } => "ConnectionQualityChanged",
        _ => return None,
    })
}

pub(super) fn start(session: &Arc<Session>, mut events: UnboundedReceiver<Event>) {
    let (send, mut pending) = mpsc::channel(MAX_EVENTS);
    let mut producer_stop = session.stop.subscribe();
    let mut consumer_stop = producer_stop.clone();
    let weak = Arc::downgrade(session);
    tokio::spawn(async move {
        loop {
            let next = tokio::select! {biased;
                _ = producer_stop.wait_for(|stopped| *stopped) => break,
                next = events.recv() => next
            };
            let Some(session) = weak.upgrade() else { break };
            if let Err(reason) = forward(&session, next, &send) {
                drop(session.finish(Some(reason)));
                break;
            }
        }
    });
    let weak = Arc::downgrade(session);
    tokio::spawn(async move {
        let mut view = View::default();
        loop {
            let next = tokio::select! {biased;
                _ = consumer_stop.wait_for(|stopped| *stopped) => break,
                next = pending.recv() => next
            };
            let (Some(session), Some((name, event))) = (weak.upgrade(), next) else {
                break;
            };
            tokio::select! {biased;
                _ = consumer_stop.wait_for(|stopped| *stopped) => break,
                result = view.handle(&session, event) => {
                    if result.is_err() {
                        tracing::warn!("LiveKit conference notification failed");
                    }
                }
            }
            session.backlog.delivered(name);
        }
    });
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "Handle terminal signals before queueing notifications"
)]
fn forward(s: &Session, next: Option<Event>, send: &mpsc::Sender<Notice>) -> Result<(), String> {
    let Some(event) = next else {
        return Err("LiveKit event stream ended".into());
    };
    match event {
        Event::Disconnected { reason } => Err(format!("{reason:?}")),
        // LiveKit dispatches the new credential before the destination roster.
        // Waiting for Moved would report those tracks in the original room.
        Event::TokenRefreshed { token } if !s.server.matches_room(&s.bot, &token) => {
            Err("bot credentials changed room or identity".into())
        }
        Event::Moved { .. } => Err("bot moved to another room".into()),
        _ => s.backlog.queue(send, event),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot() -> Event {
        Event::Connected {
            participants_with_tracks: Vec::new(),
        }
    }

    #[test]
    fn full_queue_can_skip_a_level_report_but_must_fail_on_a_lost_arrival() {
        let (tx, _rx) = mpsc::channel(1);
        let backlog = Backlog::default();
        assert!(backlog.queue(&tx, snapshot()).is_ok());
        assert!(
            backlog
                .queue(
                    &tx,
                    Event::ActiveSpeakersChanged {
                        speakers: Vec::new()
                    }
                )
                .is_ok()
        );
        let err = backlog.queue(&tx, snapshot()).err().unwrap_or_default();
        assert!(err.contains("queue unavailable"));
        assert!(
            backlog
                .report(err)
                .contains("Discarded 2 undelivered events (Connected=2)")
        );
    }

    #[test]
    fn only_unfinished_callbacks_are_counted_on_disconnect() -> Result<(), String> {
        let (tx, mut rx) = mpsc::channel(1);
        let backlog = Backlog::default();
        backlog.queue(&tx, snapshot())?;
        let (kind, _) = rx.try_recv().map_err(|e| e.to_string())?;
        assert!(backlog.report("disconnect".into()).contains("Connected=1"));
        backlog.delivered(kind);
        assert_eq!(backlog.report("disconnect".into()), "disconnect");
        Ok(())
    }
}

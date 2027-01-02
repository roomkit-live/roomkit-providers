//! Per-adapter subscriptions and a bidirectional index for concurrent SIP calls.
use super::{
    AudioPlayedCallback, AudioReceivedCallback, Ready, SipVoiceBackend, Subscribers, Unsubscribe,
    VoiceBackend, VoiceSession, VoiceSessionState, lock, playout,
};
use futures_util::FutureExt;
use roomkit::ChannelError;
use std::{
    collections::HashMap,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Mutex},
};
use tokio::sync::watch;

pub(super) struct Link {
    pub(super) session: Arc<VoiceSession>,
    pub(super) leg: Arc<VoiceSession>,
    pub(super) output: playout::Output,
    stopped: watch::Sender<bool>,
}

impl Link {
    fn stop(&self) {
        self.stopped.send_replace(true);
        self.output.close();
    }
}

#[derive(Default)]
pub(super) struct Routes {
    // A call ID can be reused after hangup. Check both session identities
    // before routing an event or removing a binding.
    links: Mutex<Bindings>,
    pub(super) audio: Arc<Subscribers<AudioReceivedCallback>>,
    pub(super) played: Arc<Subscribers<AudioPlayedCallback>>,
    pub(super) disconnected: Arc<Subscribers<Ready>>,
    subscriptions: Mutex<Vec<Unsubscribe>>,
}

#[derive(Default)]
struct Bindings {
    by_call: HashMap<String, Arc<Link>>,
    by_session: HashMap<String, String>,
}

impl Bindings {
    fn remove(&mut self, call_id: &str) -> Option<Arc<Link>> {
        let link = self.by_call.remove(call_id)?;
        self.by_session.remove(&link.session.id);
        Some(link)
    }
}

impl Routes {
    pub(super) fn len(&self) -> usize {
        lock(&self.links).by_call.len()
    }

    pub(super) fn detach(&self, session: &VoiceSession) {
        let link = {
            let mut links = lock(&self.links);
            let Some(id) = links.by_session.get(&session.id).cloned() else {
                return;
            };
            if !links
                .by_call
                .get(&id)
                .is_some_and(|l| std::ptr::eq(l.session.as_ref(), session))
            {
                return;
            }
            links.remove(&id)
        };
        if let Some(link) = link {
            link.stop();
        }
    }

    pub(super) fn bind(
        &self,
        backend: &SipVoiceBackend,
        session: Arc<VoiceSession>,
        connection: Arc<VoiceSession>,
    ) -> Result<(), ChannelError> {
        let mut links = lock(&self.links);
        if lock(&self.subscriptions).is_empty() {
            return Err("SIP realtime transport is closed".into());
        }
        let call = backend
            .rtp
            .call(&connection)
            .ok_or("expected a live SIP call on this backend")?;
        if connection.state() == VoiceSessionState::Ended
            || session.state() == VoiceSessionState::Ended
        {
            return Err("cannot bind an ended session".into());
        }
        if links.by_call.contains_key(&connection.id) || links.by_session.contains_key(&session.id)
        {
            return Err("SIP call or realtime session already bound".into());
        }
        let output = playout::Output::new(&call, &session, &self.played)?;
        lock(&session.metadata).insert("transport_sample_rate".into(), output.rate().into());
        links
            .by_session
            .insert(session.id.clone(), connection.id.clone());
        links.by_call.insert(
            connection.id.clone(),
            Arc::new(Link {
                session,
                leg: connection,
                output,
                stopped: watch::Sender::new(false),
            }),
        );
        Ok(())
    }

    pub(super) fn link(&self, session: &VoiceSession) -> Option<Arc<Link>> {
        let links = lock(&self.links);
        links
            .by_call
            .get(links.by_session.get(&session.id)?)
            .filter(|l| std::ptr::eq(l.session.as_ref(), session))
            .cloned()
    }

    pub(super) fn for_leg(&self, leg: &VoiceSession) -> Option<Arc<Link>> {
        lock(&self.links)
            .by_call
            .get(&leg.id)
            .filter(|l| std::ptr::eq(l.leg.as_ref(), leg))
            .cloned()
    }

    fn input(self: &Arc<Self>) -> AudioReceivedCallback {
        let weak = Arc::downgrade(self);
        Arc::new(move |leg, bytes| {
            let link = weak
                .upgrade()
                .and_then(|routes| Some((routes.for_leg(&leg)?, routes.audio.snapshot())));
            Box::pin(async move {
                let Some((link, callbacks)) = link else {
                    return Ok(());
                };
                let mut stop = link.stopped.subscribe();
                for callback in callbacks {
                    let result = tokio::select! {
                        biased;
                        _ = stop.wait_for(|stopped| *stopped) => break,
                        result = AssertUnwindSafe(async {
                            callback(Arc::clone(&link.session), bytes.clone()).await
                        }).catch_unwind() => result,
                    };
                    if !matches!(result, Ok(Ok(()))) {
                        tracing::warn!("SIP realtime audio callback failed");
                    }
                }
                Ok(())
            })
        })
    }

    pub(super) fn listen(self: &Arc<Self>, phone: &SipVoiceBackend) {
        let audio = phone.on_audio_received(self.input());
        let weak = Arc::downgrade(self);
        let disconnected = phone.on_call_disconnected(Arc::new(move |leg| {
            if let Some(routes) = weak.upgrade() {
                routes.hangup(&leg, true);
            }
        }));
        let released = phone.events.realtime.0.add(Arc::downgrade(self));
        let mut subscriptions = lock(&self.subscriptions);
        subscriptions.extend(audio);
        subscriptions.extend([disconnected, released]);
    }

    pub(super) fn hangup(&self, leg: &Arc<VoiceSession>, remote: bool) {
        let link = {
            let mut links = lock(&self.links);
            if !links
                .by_call
                .get(&leg.id)
                .is_some_and(|l| Arc::ptr_eq(&l.leg, leg))
            {
                return;
            }
            links.remove(&leg.id)
        };
        if let Some(link) = link {
            link.stop();
            if !remote {
                return;
            }
            for callback in self.disconnected.snapshot() {
                if catch_unwind(AssertUnwindSafe(|| callback(Arc::clone(&link.session)))).is_err() {
                    tracing::warn!("SIP realtime disconnect callback failed");
                }
            }
        }
    }

    pub(super) fn close(&self) {
        let subscriptions = std::mem::take(&mut *lock(&self.subscriptions));
        for off in subscriptions {
            off();
        }
        let links = std::mem::take(&mut *lock(&self.links));
        for link in links.by_call.into_values() {
            link.stop();
        }
    }
}

impl Drop for Routes {
    fn drop(&mut self) {
        self.close();
    }
}

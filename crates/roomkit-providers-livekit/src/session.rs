//! Own a bot connection until the SDK has finished disconnecting it.
use super::{
    Server,
    bridge::{self, Backlog},
    callbacks::Callbacks,
    lock,
    media::Tracks,
    voice::Voice,
};
use livekit::prelude::{Room, RoomEvent, RoomOptions};
use roomkit::{
    BotSession, ChannelError, ConferenceGrants,
    model::{RoomId, Timestamp},
    voice::AudioChunk,
};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::sync::{mpsc, watch};

type Key = (RoomId, String);
type Completion = Mutex<Option<watch::Receiver<Option<bool>>>>;

#[derive(Default)]
struct State {
    closed: bool,
    pending: HashSet<Key>,
    live: HashMap<String, Arc<Session>>,
}

#[derive(Default)]
pub(super) struct Sessions {
    state: Mutex<State>,
    joining: watch::Sender<()>,
}

// A cancelled join can finish at the service after the caller has gone.
// Keep the reservation until even that connection has been closed.
struct Reservation {
    owner: Arc<Sessions>,
    key: Key,
    _active: watch::Receiver<()>,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        lock(&self.owner.state).pending.remove(&self.key);
    }
}

// If the caller drops the join, the registered connection still has an owner.
struct Arrival {
    session: Option<Arc<Session>>,
    events: Option<mpsc::UnboundedReceiver<RoomEvent>>,
}

impl Drop for Arrival {
    fn drop(&mut self) {
        if let Some(session) = &self.session {
            drop(session.finish(None));
        }
    }
}

impl Sessions {
    fn reserve(self: &Arc<Self>, key: Key) -> Result<Reservation, ChannelError> {
        let mut state = lock(&self.state);
        if state.closed {
            return Err("LiveKit backend is closed".into());
        }
        if state
            .live
            .values()
            .any(|s| s.bot.room_id == key.0 && s.bot.identity == key.1)
            || !state.pending.insert(key.clone())
        {
            return Err("LiveKit bot identity already in use in this room".into());
        }
        Ok(Reservation {
            owner: Arc::clone(self),
            key,
            _active: self.joining.subscribe(),
        })
    }

    pub(super) async fn join(
        self: &Arc<Self>,
        server: &Arc<Server>,
        room: &RoomId,
        identity: &str,
        grants: ConferenceGrants,
        callbacks: Arc<Callbacks>,
    ) -> Result<BotSession, ChannelError> {
        if identity.trim().is_empty() {
            return Err("A LiveKit bot needs an identity".into());
        }
        let reservation = self.reserve((room.clone(), identity.into()))?;
        let access = server.access(
            room,
            identity,
            grants,
            roomkit::conference::BackendMintAccessOptions::default(),
            false,
        )?;
        let service = Arc::clone(server);
        let mut arrival = tokio::spawn(async move {
            let mut options = RoomOptions::default();
            options.auto_subscribe = false;
            let (rtc, events) = Room::connect(&access.url, &access.token, options)
                .await
                .map_err(|_| "LiveKit bot connection failed")?;
            let session = reservation.register(service, rtc, callbacks, grants.moderate);
            Ok::<_, ChannelError>(Arrival {
                session: Some(session),
                events: Some(events),
            })
        })
        .await
        .map_err(|_| "LiveKit connection task ended")??;
        let state = lock(&self.state);
        if state.closed {
            return Err("LiveKit backend closed during admission".into());
        }
        let events = arrival.events.take().ok_or("Missing LiveKit events")?;
        let session = arrival.session.take().ok_or("Missing LiveKit connection")?;
        bridge::start(&session, events);
        Ok(session.bot.clone())
    }

    fn find(&self, bot: &BotSession) -> Option<Arc<Session>> {
        lock(&self.state)
            .live
            .get(&bot.id)
            .filter(|s| s.bot.identity == bot.identity && s.bot.room_id == bot.room_id)
            .cloned()
    }

    pub(super) fn get(&self, bot: &BotSession) -> Result<Arc<Session>, ChannelError> {
        self.find(bot)
            .filter(|s| !*s.stop.borrow())
            .ok_or_else(|| "LiveKit bot is not connected".into())
    }

    pub(super) async fn leave(&self, bot: &BotSession) -> Result<(), ChannelError> {
        if let Some(session) = self.find(bot) {
            wait(session.finish(None)).await?;
        }
        Ok(())
    }

    pub(super) async fn close(self: &Arc<Self>) -> Result<(), ChannelError> {
        let current: Vec<_> = {
            let mut state = lock(&self.state);
            state.closed = true;
            state.live.values().cloned().collect()
        };
        let pending = current.iter().map(|s| s.finish(None)).collect::<Vec<_>>();
        // New joins have been refused. A connection still being negotiated
        // will be registered before its reservation is released.
        tokio::time::timeout(Duration::from_secs(15), self.joining.closed())
            .await
            .map_err(|_| "LiveKit bot connection still pending at shutdown")?;
        let late: Vec<_> = lock(&self.state).live.values().cloned().collect();
        let all = pending
            .into_iter()
            .chain(late.iter().map(|s| s.finish(None)));
        for result in futures_util::future::join_all(all.map(wait)).await {
            result?;
        }
        Ok(())
    }
}

impl Reservation {
    fn register(
        &self,
        server: Arc<Server>,
        rtc: Room,
        callbacks: Arc<Callbacks>,
        moderate: bool,
    ) -> Arc<Session> {
        let me = rtc.local_participant();
        let mut bot = BotSession::new(me.sid().to_string(), self.key.0.clone(), self.key.1.clone());
        if me.joined_at() > 0
            && let Ok(time) = Timestamp::from_unix_millis(me.joined_at())
        {
            bot.joined_at = time;
        }
        let session = Arc::new(Session {
            owner: Arc::downgrade(&self.owner),
            bot,
            rtc,
            callbacks,
            tracks: Mutex::new(Tracks::new(&server.config)),
            backlog: Backlog::default(),
            voice: Voice::new(server.config.publish_queue_ms),
            server,
            moderate,
            finished: Mutex::default(),
            stop: watch::Sender::new(false),
        });
        lock(&self.owner.state)
            .live
            .insert(session.bot.id.clone(), Arc::clone(&session));
        session
    }
}

async fn wait(mut reply: watch::Receiver<Option<bool>>) -> Result<(), ChannelError> {
    if reply
        .wait_for(Option::is_some)
        .await
        .is_ok_and(|value| *value == Some(true))
    {
        Ok(())
    } else {
        Err("LiveKit bot disconnect failed".into())
    }
}

pub(super) struct Session {
    owner: Weak<Sessions>,
    pub server: Arc<Server>,
    pub moderate: bool,
    pub bot: BotSession,
    pub rtc: Room,
    pub callbacks: Arc<Callbacks>,
    pub tracks: Mutex<Tracks>,
    pub voice: Voice,
    pub backlog: Backlog,
    pub stop: watch::Sender<bool>,
    finished: Completion,
}

impl Session {
    pub(super) fn subscribe(&self, id: &str, subscribe: bool) {
        lock(&self.tracks).subscribe(id, subscribe);
    }

    pub(super) async fn publish(self: &Arc<Self>, chunk: AudioChunk) -> Result<(), ChannelError> {
        self.voice.publish(self, chunk).await
    }

    pub(super) fn finish(
        self: &Arc<Self>,
        reason: Option<String>,
    ) -> watch::Receiver<Option<bool>> {
        let mut done = lock(&self.finished);
        if let Some(previous) = done.as_ref()
            && *previous.borrow() != Some(false)
        {
            return previous.clone();
        }
        self.stop.send_replace(true);
        let reason = reason.map(|why| self.backlog.report(why));
        lock(&self.tracks).clear();
        self.voice.disconnect();
        let (tx, rx) = watch::channel(None);
        *done = Some(rx.clone());
        let session = Arc::clone(self);
        tokio::spawn(async move {
            let closed = session.disconnect().await;
            if closed && let Some(owner) = session.owner.upgrade() {
                lock(&owner.state).live.remove(&session.bot.id);
            }
            tx.send_replace(Some(closed));
            if closed && let Some(reason) = reason {
                session
                    .callbacks
                    .on_bot_session_ended
                    .notify(|f| f(session.bot.clone(), reason.clone()))
                    .await;
            }
        });
        rx
    }

    async fn disconnect(&self) -> bool {
        let result = tokio::time::timeout(Duration::from_secs(4), self.rtc.close()).await;
        if matches!(result, Ok(Ok(())))
            || self.rtc.connection_state() == livekit::ConnectionState::Disconnected
        {
            return true;
        }
        // A timed-out SDK close consumes its handle. Confirm removal through
        // the service before declaring this identity free for another join.
        let me = self.rtc.local_participant();
        let Some(current) = eviction_target(
            &self.bot,
            self.rtc.name(),
            &me.identity().to_string(),
            me.sid().to_string(),
        ) else {
            return false;
        };
        // A move first changes the signalling token. While the SDK's room
        // snapshot is stale, absence from the old roster proves nothing.
        if !self.server.matches_room(&current, &self.rtc.token()) {
            return false;
        }
        let eviction =
            tokio::time::timeout(Duration::from_secs(3), self.server.evict(&current)).await;
        if matches!(eviction, Ok(Ok(()))) {
            return true;
        }
        tracing::warn!("LiveKit disconnect unconfirmed, retaining bot for retry");
        false
    }
}

fn eviction_target(
    bot: &BotSession,
    room: String,
    identity: &str,
    sid: String,
) -> Option<BotSession> {
    if identity != bot.identity || sid.is_empty() {
        return None;
    }
    Some(BotSession::new(
        sid,
        RoomId::new(room).ok()?,
        bot.identity.clone(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeout_after_a_transfer_checks_the_current_room_and_session() -> Result<(), ChannelError> {
        let bot = BotSession::new("old".into(), RoomId::new("source")?, "bot".into());
        let target =
            eviction_target(&bot, "destination".into(), "bot", "new".into()).ok_or("target")?;
        assert_eq!(target.id, "new");
        assert_eq!(target.room_id.as_str(), "destination");
        assert!(eviction_target(&bot, "destination".into(), "other", "new".into()).is_none());
        Ok(())
    }

    #[tokio::test]
    async fn shutdown_waits_for_in_flight_joins_and_refuses_duplicates() -> Result<(), ChannelError>
    {
        let owner = Arc::new(Sessions::default());
        let key = (RoomId::new("room")?, "observer".into());
        let held = owner.reserve(key.clone())?;
        assert!(owner.reserve(key.clone()).is_err());
        let closing = owner.close();
        tokio::pin!(closing);
        assert!(futures_util::poll!(&mut closing).is_pending());
        assert!(
            owner
                .reserve((RoomId::new("another")?, "bot".into()))
                .is_err()
        );
        drop(held);
        closing.await?;
        assert!(owner.reserve(key).is_err());
        Ok(())
    }
}

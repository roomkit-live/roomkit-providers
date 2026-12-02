//! What a gateway knows, which its bot reads: where it stands, the bot's
//! own user, and the guilds and channels Discord made known, as
//! discord.py's connection state keeps them.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde_json::Value;
use tokio::sync::watch;

use crate::json::{id_of, member};

/// Where a gateway stands: Python's `SourceStatus`, among its values those
/// a Discord gateway takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GatewayStatus {
    /// Not started, or stopped.
    Stopped,
    /// Started, not ready yet: the bot sends nothing then.
    Connecting,
    /// Ready: every guild Discord announced arrived, or stopped coming. It
    /// stays so while the connection is resumed or made again.
    Connected,
    /// Discord closed the connection for good: a token it refused, an
    /// intent the application is not granted.
    Error,
}

/// The guild types of channel discord.py keeps (its channel factory): a
/// text, a voice, a category, an announcement, a stage, a forum and a
/// media channel.
const GUILD_CHANNELS: [u64; 7] = [0, 2, 4, 5, 13, 15, 16];

/// A guild channel or a thread the gateway made known.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Channel {
    /// Its id.
    pub(crate) id: String,
    /// The guild it is in.
    pub(crate) guild_id: String,
    /// Its name, `""` where it has none.
    pub(crate) name: String,
    /// The channel a thread is in.
    parent_id: Option<String>,
    /// Whether it is a thread.
    thread: bool,
}

/// What the gateway made known.
#[derive(Debug, Default)]
pub(crate) struct Cache {
    /// The bot's own user, as READY names it.
    pub(crate) bot_user_id: Option<String>,
    /// The guilds that arrived.
    guilds: HashSet<String>,
    /// The channels and threads of those guilds, by id.
    channels: HashMap<String, Channel>,
    /// The guilds READY announced that have not arrived yet.
    pending: HashSet<String>,
}

impl Cache {
    /// READY: everything known before is forgotten, as discord.py clears
    /// its state; the bot's user and the guilds to wait for are its.
    /// Whether no guild is to be waited for.
    pub(crate) fn ready(&mut self, data: &Value) -> bool {
        *self = Self::default();
        self.bot_user_id = id_of(member(member(data, "user"), "id"));
        let guilds = member(data, "guilds").as_array().into_iter().flatten();
        self.pending = guilds
            .filter_map(|guild| id_of(member(guild, "id")))
            .collect();
        self.pending.is_empty()
    }

    /// `GUILD_CREATE`: the guild, its channels and its threads, in place of
    /// what was known of it. One still unavailable is left out, as
    /// discord.py leaves it. Whether it was among the guilds READY
    /// announced.
    pub(crate) fn guild_created(&mut self, data: &Value) -> bool {
        let Some(id) = id_of(member(data, "id")) else {
            return false;
        };
        if member(data, "unavailable") == true {
            return false;
        }
        self.channels.retain(|_, channel| channel.guild_id != id);
        let channels = member(data, "channels").as_array().into_iter().flatten();
        for channel in channels.filter(|channel| is_guild_channel(channel)) {
            self.keep(channel, &id, false);
        }
        for thread in member(data, "threads").as_array().into_iter().flatten() {
            self.keep(thread, &id, true);
        }
        self.guilds.insert(id.clone());
        self.pending.remove(&id)
    }

    /// `GUILD_DELETE`: the guild and its channels forgotten, unless it is
    /// only unavailable, which discord.py keeps.
    pub(crate) fn guild_deleted(&mut self, data: &Value) {
        let Some(id) = id_of(member(data, "id")) else {
            return;
        };
        if member(data, "unavailable") == true {
            return;
        }
        self.guilds.remove(&id);
        self.pending.remove(&id);
        self.channels.retain(|_, channel| channel.guild_id != id);
    }

    /// `CHANNEL_CREATE`, `CHANNEL_UPDATE`: a channel of a guild that arrived,
    /// of a type discord.py keeps.
    pub(crate) fn channel_set(&mut self, data: &Value) {
        if let Some(guild_id) = self.guild_of(data)
            && is_guild_channel(data)
        {
            self.keep(data, &guild_id, false);
        }
    }

    /// `THREAD_CREATE`, `THREAD_UPDATE`: a thread of a guild that arrived.
    pub(crate) fn thread_set(&mut self, data: &Value) {
        if let Some(guild_id) = self.guild_of(data) {
            self.keep(data, &guild_id, true);
        }
    }

    /// `CHANNEL_DELETE`, `THREAD_DELETE`: the channel forgotten.
    pub(crate) fn channel_deleted(&mut self, data: &Value) {
        if let Some(id) = id_of(member(data, "id")) {
            self.channels.remove(&id);
        }
    }

    /// `THREAD_LIST_SYNC`: the threads of the channels it names (of the
    /// whole guild where it names none) replaced by those it lists.
    pub(crate) fn threads_synced(&mut self, data: &Value) {
        let Some(guild_id) = self.guild_of(data) else {
            return;
        };
        let parents: Option<HashSet<String>> = member(data, "channel_ids")
            .as_array()
            .map(|ids| ids.iter().filter_map(id_of).collect());
        self.channels.retain(|_, channel| {
            let synced = channel.thread
                && channel.guild_id == guild_id
                && parents.as_ref().is_none_or(|parents| {
                    channel
                        .parent_id
                        .as_ref()
                        .is_some_and(|parent| parents.contains(parent))
                });
            !synced
        });
        for thread in member(data, "threads").as_array().into_iter().flatten() {
            self.keep(thread, &guild_id, true);
        }
    }

    /// Whether a guild READY announced has not arrived yet.
    pub(crate) fn waiting(&self) -> bool {
        !self.pending.is_empty()
    }

    /// The channel or thread `id`, where the gateway made it known.
    pub(crate) fn channel(&self, id: &str) -> Option<&Channel> {
        self.channels.get(id)
    }

    /// Whether the guild `id` arrived.
    pub(crate) fn has_guild(&self, id: &str) -> bool {
        self.guilds.contains(id)
    }

    /// The guild `data` names, where it arrived.
    fn guild_of(&self, data: &Value) -> Option<String> {
        id_of(member(data, "guild_id")).filter(|id| self.guilds.contains(id))
    }

    /// Keeps `data`, a channel or a thread of the guild `guild_id`.
    fn keep(&mut self, data: &Value, guild_id: &str, thread: bool) {
        let Some(id) = id_of(member(data, "id")) else {
            return;
        };
        let name = member(data, "name").as_str().unwrap_or_default().to_owned();
        let channel = Channel {
            id: id.clone(),
            guild_id: guild_id.to_owned(),
            name,
            parent_id: id_of(member(data, "parent_id")),
            thread,
        };
        self.channels.insert(id, channel);
    }
}

/// Whether `data` is a guild channel of a type discord.py keeps.
fn is_guild_channel(data: &Value) -> bool {
    member(data, "type")
        .as_u64()
        .is_some_and(|kind| GUILD_CHANNELS.contains(&kind))
}

/// What a gateway and the bots built over it share.
#[derive(Debug)]
pub(crate) struct Shared {
    status: watch::Sender<GatewayStatus>,
    cache: Mutex<Cache>,
}

impl Shared {
    /// A gateway not started.
    pub(crate) fn new() -> Self {
        Self {
            status: watch::Sender::new(GatewayStatus::Stopped),
            cache: Mutex::new(Cache::default()),
        }
    }

    /// Where the gateway stands.
    pub(crate) fn status(&self) -> GatewayStatus {
        *self.status.borrow()
    }

    /// The gateway stands at `status` now.
    pub(crate) fn set_status(&self, status: GatewayStatus) {
        self.status.send_replace(status);
    }

    /// What the gateway made known, to read or to change.
    pub(crate) fn cache(&self) -> MutexGuard<'_, Cache> {
        self.cache.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns once the gateway stands otherwise than connecting: whether
    /// it is connected.
    pub(crate) async fn settled(&self) -> bool {
        let mut status = self.status.subscribe();
        let settled = status.wait_for(|status| *status != GatewayStatus::Connecting);
        settled
            .await
            .is_ok_and(|status| *status == GatewayStatus::Connected)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::Cache;

    fn guild() -> serde_json::Value {
        json!({"id": "100", "channels": [
            {"id": "110", "type": 4, "name": "Text"},
            {"id": "111", "type": 0, "name": "general", "parent_id": "110"},
            {"id": "119", "type": 99, "name": "unknown"},
        ], "threads": [{"id": "120", "type": 11, "name": "help", "parent_id": "111"}]})
    }

    #[test]
    fn the_channels_of_the_guilds_are_kept_as_discord_py_keeps_them() {
        let mut cache = Cache::default();
        let ready = json!({"user": {"id": "1"}, "guilds": [{"id": "100", "unavailable": true}]});
        assert!(!cache.ready(&ready));
        assert!(cache.guild_created(&guild()));
        assert_eq!(cache.bot_user_id.as_deref(), Some("1"));
        assert_eq!(
            cache.channel("111").map(|c| c.name.as_str()),
            Some("general")
        );
        assert!(
            cache.channel("119").is_none(),
            "a type discord.py does not keep"
        );
        cache.thread_set(&json!({"id": "121", "guild_id": "100", "type": 11, "parent_id": "112"}));
        cache.threads_synced(&json!({"guild_id": "100", "channel_ids": ["111"], "threads": []}));
        assert!(
            cache.channel("120").is_none(),
            "a thread of a synced channel"
        );
        assert!(
            cache.channel("121").is_some(),
            "a thread of another channel"
        );
        cache.channel_set(&json!({"id": "150", "guild_id": "999", "type": 0, "name": "x"}));
        assert!(
            cache.channel("150").is_none(),
            "a channel of a guild not arrived"
        );
        cache.guild_deleted(&json!({"id": "100", "unavailable": true}));
        assert!(cache.has_guild("100"), "an unavailable guild is kept");
        cache.guild_deleted(&json!({"id": "100"}));
        assert!(cache.channel("111").is_none() && !cache.has_guild("100"));
    }
}

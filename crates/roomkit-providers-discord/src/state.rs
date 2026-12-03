//! What a gateway knows, which its bot reads: where it stands, the bot's
//! own user, and the guilds and channels Discord made known, as
//! discord.py's connection state keeps them.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde_json::Value;
use tokio::sync::watch;

use crate::gateway::DiscordLog;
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

/// The types of channel discord.py makes no `discord.abc.Messageable` of: a
/// category (its `CategoryChannel`), a forum and a media channel (its
/// `ForumChannel`). A message is sent to none of them.
const NOT_MESSAGEABLE: [u64; 3] = [4, 15, 16];

/// Whether a channel of type `kind` takes a message, as discord.py's class
/// of it is a `Messageable`.
pub(crate) fn takes_messages(kind: Option<u64>) -> bool {
    !kind.is_some_and(|kind| NOT_MESSAGEABLE.contains(&kind))
}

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
    /// Its type, as Discord numbers it.
    kind: Option<u64>,
}

impl Channel {
    /// Whether it takes a message: a thread does, as any channel but a
    /// category, a forum and a media channel.
    pub(crate) fn takes_messages(&self) -> bool {
        self.thread || takes_messages(self.kind)
    }
}

/// What the gateway made known.
#[derive(Debug, Default)]
pub(crate) struct Cache {
    /// The bot's own user, as READY names it.
    pub(crate) bot_user_id: Option<String>,
    /// The bot's own user, as discord.py's `str()` writes it.
    bot_user: String,
    /// The guilds known: those READY announced, then those that arrived.
    guilds: HashSet<String>,
    /// The guilds known and their names, in discord.py's order: READY's,
    /// then each new one as it arrived; `""` for one that has not.
    guild_names: Vec<(String, String)>,
    /// The channels and threads of those guilds, by id.
    channels: HashMap<String, Channel>,
    /// The guilds READY announced that have not arrived yet.
    pending: HashSet<String>,
}

impl Cache {
    /// READY: everything known before is forgotten, as discord.py clears
    /// its state; the bot's user and the guilds to wait for are its. Those
    /// guilds are known from then on, unavailable until they arrive, as
    /// discord.py adds each READY lists. Whether no guild is to be waited
    /// for.
    pub(crate) fn ready(&mut self, data: &Value) -> bool {
        *self = Self::default();
        let user = member(data, "user");
        self.bot_user_id = id_of(member(user, "id"));
        self.bot_user = written_user(user);
        for guild in member(data, "guilds").as_array().into_iter().flatten() {
            if let Some(id) = id_of(member(guild, "id")) {
                self.named(&id, guild);
                self.pending.insert(id);
            }
        }
        self.guilds.clone_from(&self.pending);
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
        self.named(&id, data);
        self.guilds.insert(id.clone());
        self.pending.remove(&id)
    }

    /// The guild `id`'s name, as `data` gives it, in place of the one known,
    /// else after the guilds known, as discord.py's cache of guilds keeps
    /// their order.
    fn named(&mut self, id: &str, data: &Value) {
        let name = member(data, "name").as_str().unwrap_or_default().to_owned();
        match self.guild_names.iter_mut().find(|(known, _)| known == id) {
            Some(known) => known.1 = name,
            None => self.guild_names.push((id.to_owned(), name)),
        }
    }

    /// The line Python's source logs once the gateway is ready: the bot's
    /// user and the guilds' names, as discord.py's client holds them.
    pub(crate) fn ready_line(&self) -> DiscordLog {
        DiscordLog::Ready {
            user: self.bot_user.clone(),
            guilds: self
                .guild_names
                .iter()
                .map(|(_, name)| name.clone())
                .collect(),
        }
    }

    /// A dispatch `event` of the guilds, their channels or their threads,
    /// whose payload is `data`, as discord.py's connection state reads it.
    /// Any other event changes nothing.
    pub(crate) fn changed(&mut self, event: &str, data: &Value) {
        match event {
            "GUILD_DELETE" => self.guild_deleted(data),
            "CHANNEL_CREATE" => self.channel_created(data),
            "CHANNEL_UPDATE" => self.channel_updated(data),
            "CHANNEL_DELETE" => self.channel_deleted(data),
            "THREAD_CREATE" => self.thread_created(data),
            "THREAD_UPDATE" => self.thread_updated(data),
            "THREAD_DELETE" => self.thread_deleted(data),
            "THREAD_LIST_SYNC" => self.threads_synced(data),
            _ => {}
        }
    }

    /// `GUILD_DELETE`: the guild and its channels forgotten, unless it is
    /// only unavailable, which discord.py keeps.
    fn guild_deleted(&mut self, data: &Value) {
        let Some(id) = id_of(member(data, "id")) else {
            return;
        };
        if member(data, "unavailable") == true {
            return;
        }
        self.guilds.remove(&id);
        self.guild_names.retain(|(known, _)| *known != id);
        self.pending.remove(&id);
        self.channels.retain(|_, channel| channel.guild_id != id);
    }

    /// `CHANNEL_CREATE`: a channel of a guild known, of a type discord.py
    /// keeps.
    fn channel_created(&mut self, data: &Value) {
        if let Some(guild_id) = self.guild_of(data)
            && is_guild_channel(data)
        {
            self.keep(data, &guild_id, false);
        }
    }

    /// `CHANNEL_UPDATE`: a channel known, as it is now. One not known is
    /// discarded, as discord.py discards it.
    fn channel_updated(&mut self, data: &Value) {
        if let Some(guild_id) = self.guild_of(data)
            && self.known(data, false).is_some()
        {
            self.keep(data, &guild_id, false);
        }
    }

    /// `CHANNEL_DELETE`: a channel known forgotten, and its threads with it
    /// (discord.py's `_remove_threads_by_channel`).
    fn channel_deleted(&mut self, data: &Value) {
        if self.guild_of(data).is_none() {
            return;
        }
        let Some(id) = self.known(data, false) else {
            return;
        };
        self.channels.remove(&id);
        let parent = Some(id);
        self.channels
            .retain(|_, channel| !(channel.thread && channel.parent_id == parent));
    }

    /// `THREAD_CREATE`: a thread of a guild known.
    fn thread_created(&mut self, data: &Value) {
        if let Some(guild_id) = self.guild_of(data) {
            self.keep(data, &guild_id, true);
        }
    }

    /// `THREAD_UPDATE`: a thread known, as it is now, forgotten once it is
    /// archived; one not known kept unless it is archived (discord.py's).
    fn thread_updated(&mut self, data: &Value) {
        let Some(guild_id) = self.guild_of(data) else {
            return;
        };
        let archived = member(member(data, "thread_metadata"), "archived") == true;
        match (self.known(data, true), archived) {
            (Some(id), true) => drop(self.channels.remove(&id)),
            (None, true) => {}
            (Some(_) | None, false) => self.keep(data, &guild_id, true),
        }
    }

    /// `THREAD_DELETE`: a thread known forgotten.
    fn thread_deleted(&mut self, data: &Value) {
        if self.guild_of(data).is_none() {
            return;
        }
        if let Some(id) = self.known(data, true) {
            self.channels.remove(&id);
        }
    }

    /// `THREAD_LIST_SYNC`: the threads of the channels it names (of the
    /// whole guild where it names none) replaced by those it lists.
    fn threads_synced(&mut self, data: &Value) {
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

    /// Whether the guild `id` is known: announced by READY, or arrived.
    pub(crate) fn has_guild(&self, id: &str) -> bool {
        self.guilds.contains(id)
    }

    /// The guild `data` names, where it is known.
    fn guild_of(&self, data: &Value) -> Option<String> {
        id_of(member(data, "guild_id")).filter(|id| self.guilds.contains(id))
    }

    /// The id of `data`, where it is a channel known (`thread` false) or a
    /// thread known (`thread` true): discord.py looks the one up in its
    /// guild's channels, the other in its guild's threads.
    fn known(&self, data: &Value, thread: bool) -> Option<String> {
        let id = id_of(member(data, "id"))?;
        let channel = self.channels.get(&id)?;
        (channel.thread == thread).then_some(id)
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
            kind: member(data, "type").as_u64(),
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
    /// Why the gateway stands in error, where it does.
    error: Mutex<Option<String>>,
}

impl Shared {
    /// A gateway not started.
    pub(crate) fn new() -> Self {
        Self {
            status: watch::Sender::new(GatewayStatus::Stopped),
            cache: Mutex::new(Cache::default()),
            error: Mutex::new(None),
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

    /// The gateway is started: connecting, what an earlier connection
    /// ended in error with forgotten.
    pub(crate) fn started(&self) {
        let mut error = self.error.lock().unwrap_or_else(PoisonError::into_inner);
        *error = None;
        self.status.send_replace(GatewayStatus::Connecting);
    }

    /// The connection stands at `status` now, unless the gateway was
    /// stopped meanwhile: a connection ending once its gateway is stopped
    /// or dropped brings it back to no other status.
    pub(crate) fn advance(&self, status: GatewayStatus) {
        self.status.send_if_modified(|current| {
            let moved = *current != GatewayStatus::Stopped && *current != status;
            if moved {
                *current = status;
            }
            moved
        });
    }

    /// Why the gateway stands in error: what its last connection, since it
    /// was last started, ended in error with; `None` where none did.
    pub(crate) fn error(&self) -> Option<String> {
        self.error
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The connection ended in error, which `said` says, unless the
    /// gateway was stopped meanwhile: a stopped gateway records nothing.
    pub(crate) fn failed(&self, said: String) {
        let mut error = self.error.lock().unwrap_or_else(PoisonError::into_inner);
        self.status.send_if_modified(|current| {
            if *current == GatewayStatus::Stopped {
                return false;
            }
            *error = Some(said);
            let moved = *current != GatewayStatus::Error;
            *current = GatewayStatus::Error;
            moved
        });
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

/// The user `data` names, as discord.py's `str()` writes one: its name,
/// then `#` and its discriminator where it has one other than `0`.
fn written_user(data: &Value) -> String {
    let name = member(data, "username").as_str().unwrap_or_default();
    match member(data, "discriminator").as_str() {
        Some(discriminator) if discriminator != "0" => format!("{name}#{discriminator}"),
        _ => name.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{Cache, GatewayStatus, Shared};
    use crate::gateway::DiscordLog;

    fn guild() -> Value {
        json!({"id": "100", "channels": [
            {"id": "110", "type": 4, "name": "Text"},
            {"id": "111", "type": 0, "name": "general", "parent_id": "110"},
            {"id": "119", "type": 99, "name": "unknown"},
        ], "threads": [{"id": "120", "type": 11, "name": "help", "parent_id": "111"}]})
    }

    /// A cache after READY announced the guild `100`, and its arrival.
    fn arrived() -> Cache {
        let mut cache = Cache::default();
        let ready = json!({"user": {"id": "1"}, "guilds": [{"id": "100", "unavailable": true}]});
        assert!(!cache.ready(&ready));
        assert!(cache.guild_created(&guild()));
        cache
    }

    // The line of a ready gateway names the bot's user as discord.py's
    // `str()` writes it, and the guilds known in discord.py's order:
    // READY's, then a new one; one that has not arrived, or is unavailable
    // again, named `""`; one deleted left out.
    #[test]
    fn the_ready_line_names_the_user_and_the_guilds_as_discord_py_holds_them() {
        let mut cache = Cache::default();
        let unavailable = |id: &str| json!({"id": id, "unavailable": true});
        let user = json!({"id": "1", "username": "bot", "discriminator": "0042"});
        let guilds = [unavailable("100"), unavailable("200"), unavailable("300")];
        cache.ready(&json!({"user": user, "guilds": guilds}));
        cache.guild_created(&json!({"id": "200", "name": "Second"}));
        cache.guild_created(&json!({"id": "100", "name": "First"}));
        cache.guild_created(&json!({"id": "400", "name": "Joined"}));
        cache.guild_created(&json!({"id": "500", "name": "Left"}));
        cache.changed("GUILD_DELETE", &unavailable("300"));
        cache.changed("GUILD_DELETE", &json!({"id": "500"}));
        let ready = DiscordLog::Ready {
            user: "bot#0042".to_owned(),
            guilds: ["First", "Second", "", "Joined"]
                .map(str::to_owned)
                .to_vec(),
        };
        assert_eq!(cache.ready_line(), ready);
        let user = json!({"id": "1", "username": "bot", "discriminator": "0"});
        cache.ready(&json!({"user": user, "guilds": []}));
        let ready = DiscordLog::Ready {
            user: "bot".to_owned(),
            guilds: Vec::new(),
        };
        assert_eq!(cache.ready_line(), ready, "a user of no discriminator");
    }

    #[test]
    fn the_channels_of_the_guilds_are_kept_as_discord_py_keeps_them() {
        let mut cache = arrived();
        assert_eq!(cache.bot_user_id.as_deref(), Some("1"));
        assert_eq!(
            cache.channel("111").map(|c| c.name.as_str()),
            Some("general")
        );
        assert!(
            cache.channel("119").is_none(),
            "a type discord.py does not keep"
        );
        let thread = json!({"id": "121", "guild_id": "100", "type": 11, "parent_id": "112"});
        cache.changed("THREAD_CREATE", &thread);
        let synced = json!({"guild_id": "100", "channel_ids": ["111"], "threads": []});
        cache.changed("THREAD_LIST_SYNC", &synced);
        assert!(
            cache.channel("120").is_none(),
            "a thread of a synced channel"
        );
        assert!(
            cache.channel("121").is_some(),
            "a thread of another channel"
        );
        let elsewhere = json!({"id": "150", "guild_id": "999", "type": 0, "name": "x"});
        cache.changed("CHANNEL_CREATE", &elsewhere);
        assert!(
            cache.channel("150").is_none(),
            "a channel of a guild not known"
        );
        cache.changed("GUILD_DELETE", &json!({"id": "100", "unavailable": true}));
        assert!(cache.has_guild("100"), "an unavailable guild is kept");
        cache.changed("GUILD_DELETE", &json!({"id": "100"}));
        assert!(cache.channel("111").is_none() && !cache.has_guild("100"));
    }

    // discord.py's classes of a category, a forum and a media channel are
    // no `Messageable`: the cache keeps them, as channels that take no
    // message; every other channel and thread takes one.
    #[test]
    fn a_category_a_forum_and_a_media_channel_take_no_message() {
        let mut cache = Cache::default();
        cache.ready(&json!({"user": {"id": "1"}, "guilds": [{"id": "100", "unavailable": true}]}));
        let channels: Vec<Value> = [0, 2, 4, 5, 13, 15, 16]
            .iter()
            .map(|kind| json!({"id": format!("{}", 200 + kind), "type": kind, "name": "c"}))
            .collect();
        let threads = json!([{"id": "300", "type": 11, "name": "t", "parent_id": "200"}]);
        cache.guild_created(&json!({"id": "100", "channels": channels, "threads": threads}));
        let taking = |id: &str| cache.channel(id).map(super::Channel::takes_messages);
        for (id, takes) in [
            ("200", true),
            ("202", true),
            ("204", false),
            ("205", true),
            ("213", true),
            ("215", false),
            ("216", false),
            ("300", true),
        ] {
            assert_eq!(taking(id), Some(takes), "{id}");
        }
    }

    // discord.py's `parse_guild_create` returns at once for a guild still
    // unavailable: nothing of it is kept, and it is still awaited.
    #[test]
    fn an_unavailable_guild_create_changes_nothing() {
        let mut cache = Cache::default();
        cache.ready(&json!({"user": {"id": "1"}, "guilds": [{"id": "100", "unavailable": true}]}));
        let mut unavailable = guild();
        unavailable["unavailable"] = Value::Bool(true);
        assert!(!cache.guild_created(&unavailable), "not an arrival");
        assert!(cache.waiting(), "the guild is still awaited");
        assert!(cache.channel("111").is_none(), "none of its channels kept");
    }

    // discord.py's `parse_channel_delete`: the channel forgotten, and its
    // threads with it (`_remove_threads_by_channel`).
    #[test]
    fn a_deleted_channel_takes_its_threads_with_it() {
        let mut cache = arrived();
        cache.changed(
            "CHANNEL_DELETE",
            &json!({"id": "111", "guild_id": "100", "type": 0}),
        );
        assert!(cache.channel("111").is_none(), "the channel forgotten");
        assert!(cache.channel("120").is_none(), "its thread forgotten");
        assert!(cache.channel("110").is_some(), "another channel kept");
    }

    // discord.py's `parse_channel_update` discards a channel it does not
    // know, and updates one it knows.
    #[test]
    fn an_update_of_an_unknown_channel_is_discarded() {
        let mut cache = arrived();
        let unknown = json!({"id": "150", "guild_id": "100", "type": 0, "name": "new"});
        cache.changed("CHANNEL_UPDATE", &unknown);
        assert!(cache.channel("150").is_none(), "an unknown channel added");
        let renamed = json!({"id": "111", "guild_id": "100", "type": 0, "name": "renamed"});
        cache.changed("CHANNEL_UPDATE", &renamed);
        let name = cache.channel("111").map(|channel| channel.name.as_str());
        assert_eq!(name, Some("renamed"));
    }

    // discord.py's `parse_thread_update`: a thread known is forgotten once
    // archived; one not known is kept unless it is archived.
    #[test]
    fn an_archived_thread_is_forgotten_and_never_kept() {
        let mut cache = arrived();
        let archived = |id: &str| {
            json!({"id": id, "guild_id": "100", "type": 11, "parent_id": "111",
                   "thread_metadata": {"archived": true}})
        };
        cache.changed("THREAD_UPDATE", &archived("120"));
        assert!(cache.channel("120").is_none(), "an archived thread kept");
        cache.changed("THREAD_UPDATE", &archived("122"));
        assert!(
            cache.channel("122").is_none(),
            "an unknown archived thread added"
        );
        let open = json!({"id": "123", "guild_id": "100", "type": 11, "parent_id": "111",
                          "thread_metadata": {"archived": false}});
        cache.changed("THREAD_UPDATE", &open);
        assert!(
            cache.channel("123").is_some(),
            "an unknown open thread kept"
        );
    }

    // A connection that reads its READY, or ends, once its gateway was
    // stopped or dropped leaves the gateway stopped: its bots send nothing.
    #[test]
    fn a_connection_brings_a_stopped_gateway_back_to_no_status() {
        let shared = Shared::new();
        shared.advance(GatewayStatus::Connected);
        assert_eq!(shared.status(), GatewayStatus::Stopped);
        shared.set_status(GatewayStatus::Connecting);
        shared.advance(GatewayStatus::Connected);
        assert_eq!(shared.status(), GatewayStatus::Connected);
    }

    // A connection that ends in error once its gateway was stopped records
    // nothing: the gateway stays stopped, with no error.
    #[test]
    fn a_stopped_gateway_records_no_failure() {
        let shared = Shared::new();
        shared.failed("Discord closed the gateway's connection: 4004".to_owned());
        assert_eq!(shared.status(), GatewayStatus::Stopped);
        assert_eq!(shared.error(), None);
    }

    // A gateway started again forgets what its last connection ended in
    // error with: connected, it reports no error.
    #[test]
    fn a_start_forgets_the_last_failure() {
        let shared = Shared::new();
        shared.started();
        shared.failed("Discord closed the gateway's connection: 4004".to_owned());
        assert_eq!(shared.status(), GatewayStatus::Error);
        assert!(shared.error().is_some());
        shared.started();
        shared.advance(GatewayStatus::Connected);
        assert_eq!(shared.status(), GatewayStatus::Connected);
        assert_eq!(shared.error(), None);
    }
}

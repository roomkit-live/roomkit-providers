//! What the gateway hands on of a dispatch: a message, as Python's
//! `parse_discord_message` reads it, and a reaction, as Python's source
//! hands it to `on_event`.

use roomkit_core::model::{
    ChannelId, EventContent, InboundMessage, MediaContent, Metadata, TextContent,
};
use serde::Serialize;
use serde_json::Value;

use crate::json::{id_of, member};
use crate::state::Cache;

/// The media type of an attachment Discord names none of.
const UNTYPED: &str = "application/octet-stream";

/// Whether a reaction was added or removed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ReactionAction {
    /// `MESSAGE_REACTION_ADD`.
    Add,
    /// `MESSAGE_REACTION_REMOVE`.
    Remove,
}

/// A reaction added to a message or removed from it: the dict Python's
/// source hands `on_event`, with the same members, each a string.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DiscordReaction {
    /// Added or removed.
    pub action: ReactionAction,
    /// The emoji as Discord writes it in a message: a Unicode emoji as it
    /// is, a custom one `<:name:id>`, an animated one `<a:name:id>`.
    pub emoji: String,
    /// The user who reacted, the bot itself among them.
    pub user_id: String,
    /// The message reacted to.
    pub message_id: String,
    /// The channel of the message.
    pub channel_id: String,
}

/// The reaction a `MESSAGE_REACTION_ADD` or `MESSAGE_REACTION_REMOVE`
/// dispatch, `data`, carries.
pub(crate) fn reaction(action: ReactionAction, data: &Value) -> DiscordReaction {
    let id = |name: &str| id_of(&data[name]).unwrap_or_default();
    DiscordReaction {
        action,
        emoji: emoji_text(member(data, "emoji")),
        user_id: id("user_id"),
        message_id: id("message_id"),
        channel_id: id("channel_id"),
    }
}

/// An emoji as discord.py's `str(PartialEmoji)` writes it: a name that is
/// none written `_`.
fn emoji_text(emoji: &Value) -> String {
    let name = member(emoji, "name")
        .as_str()
        .filter(|name| !name.is_empty());
    let name = name.unwrap_or("_");
    match id_of(member(emoji, "id")) {
        None => name.to_owned(),
        Some(id) if member(emoji, "animated") == true => format!("<a:{name}:{id}>"),
        Some(id) => format!("<:{name}:{id}>"),
    }
}

/// How the gateway reads a message.
#[derive(Clone, Debug)]
pub(crate) struct Reader {
    /// The channel the messages arrive on: the source's `channel_id`.
    pub(crate) channel_id: ChannelId,
    /// Whether another bot's messages are left out.
    pub(crate) ignore_bots: bool,
}

impl Reader {
    /// The message a `MESSAGE_CREATE` dispatch, `data`, brings, as Python's
    /// `parse_discord_message` reads it, `cache` what the gateway made
    /// known: `None` for the bot's own message, another bot's where they
    /// are left out, and one that carries neither text nor attachment.
    pub(crate) fn message(&self, data: &Value, cache: &Cache) -> Option<InboundMessage> {
        let author = member(data, "author");
        let author_id = id_of(member(author, "id"));
        if author_id.is_some() && author_id == cache.bot_user_id {
            return None;
        }
        let author_bot = member(author, "bot") == true;
        if self.ignore_bots && author_bot {
            return None;
        }
        let text = member(data, "content").as_str().unwrap_or_default();
        let attachments = member(data, "attachments")
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        let content = content_of(text, attachments)?;
        let message_id = id_of(member(data, "id")).unwrap_or_default();
        let metadata = metadata_of(data, cache, author_bot, &message_id, attachments);
        let reference = member(member(data, "message_reference"), "message_id");
        let mut message = InboundMessage::new(
            self.channel_id.clone(),
            author_id.unwrap_or_default(),
            content,
        );
        // discord.py reads the id as an integer, and no id of 0 as none.
        message.thread_id = id_of(reference).filter(|id| !id.trim_start_matches('0').is_empty());
        message.external_id = Some(message_id.clone());
        message.idempotency_key = Some(message_id);
        message.metadata = metadata;
        Some(message)
    }
}

/// The content of a message of `text` and `attachments`: the first
/// attachment that has a URL, its caption the text; else the text; `None`
/// where there is neither (Python's `_build_content`). An attachment whose
/// URL the core refuses drops the message, as Python's model refuses it.
fn content_of(text: &str, attachments: &[Value]) -> Option<EventContent> {
    let first = attachments.first();
    let url = first
        .and_then(|first| member(first, "url").as_str())
        .filter(|url| !url.is_empty());
    if let (Some(attachment), Some(url)) = (first, url) {
        let mime = member(attachment, "content_type")
            .as_str()
            .filter(|mime| !mime.is_empty());
        let mut media = match MediaContent::new(url, mime.unwrap_or(UNTYPED)) {
            Ok(media) => media,
            Err(refused) => {
                tracing::warn!(%refused, "a Discord attachment the core refuses");
                return None;
            }
        };
        media.filename = member(attachment, "filename").as_str().map(str::to_owned);
        media.size_bytes = member(attachment, "size").as_u64();
        media.caption = (!text.is_empty()).then(|| text.to_owned());
        return Some(EventContent::Media(media));
    }
    (!text.is_empty()).then(|| EventContent::Text(TextContent::new(text)))
}

/// What Python's parser writes of a message in its metadata: its guild
/// where the gateway made it known, its channel and that channel's name,
/// its author's name as Discord shows it, whether the author is a bot, the
/// message's id, and every attachment's URL where it has more than one.
fn metadata_of(
    data: &Value,
    cache: &Cache,
    author_bot: bool,
    message_id: &str,
    attachments: &[Value],
) -> Metadata {
    let guild_id = id_of(member(data, "guild_id")).filter(|id| cache.has_guild(id));
    let channel_id = id_of(member(data, "channel_id")).unwrap_or_default();
    // A guild's channel, which discord.py resolves in the guild it knows.
    let channel = guild_id.as_ref().and_then(|_| cache.channel(&channel_id));
    let channel_name = channel
        .map(|channel| channel.name.clone())
        .unwrap_or_default();
    let mut metadata = Metadata::new();
    metadata.insert("guild_id".to_owned(), guild_id.unwrap_or_default().into());
    metadata.insert("channel_id".to_owned(), channel_id.into());
    metadata.insert("channel_name".to_owned(), channel_name.into());
    metadata.insert("author_name".to_owned(), author_name(data).into());
    metadata.insert("author_bot".to_owned(), author_bot.into());
    metadata.insert("message_id".to_owned(), message_id.into());
    if attachments.len() > 1 {
        let urls = attachments
            .iter()
            .map(|attachment| Value::from(member(attachment, "url").as_str().unwrap_or_default()));
        metadata.insert("attachment_urls".to_owned(), Value::Array(urls.collect()));
    }
    metadata
}

/// The author's name as discord.py's `display_name` gives it: the
/// member's nickname in a guild, else the user's global name, else the
/// user's name.
fn author_name(data: &Value) -> String {
    let author = member(data, "author");
    let named = |value: &Value| {
        value
            .as_str()
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
    };
    named(member(member(data, "member"), "nick"))
        .or_else(|| named(member(author, "global_name")))
        .or_else(|| named(member(author, "username")))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use roomkit_core::model::ChannelId;
    use serde_json::json;

    use super::{Reader, emoji_text};
    use crate::state::Cache;

    // discord.py's `parse_ready` adds each guild READY lists: a message of
    // one, before its `GUILD_CREATE`, is of that guild (its channel not
    // known yet, so of no name).
    #[test]
    fn a_message_of_a_guild_ready_announced_names_it() {
        let mut cache = Cache::default();
        cache.ready(&json!({"user": {"id": "1"}, "guilds": [{"id": "100", "unavailable": true}]}));
        let reader = Reader {
            channel_id: ChannelId::new("discord").unwrap(),
            ignore_bots: true,
        };
        let data = json!({"id": "900", "guild_id": "100", "channel_id": "111", "content": "hi",
                          "author": {"id": "7", "username": "ann"}, "attachments": []});
        let message = reader.message(&data, &cache).unwrap();
        assert_eq!(message.metadata["guild_id"], "100");
        assert_eq!(message.metadata["channel_name"], "");
    }

    // discord.py's `str(PartialEmoji)` of each.
    #[test]
    fn an_emoji_is_written_as_discord_py_writes_it() {
        let written = [
            (json!({"id": null, "name": "\u{1f44d}"}), "\u{1f44d}"),
            (json!({"id": "7", "name": "party"}), "<:party:7>"),
            (
                json!({"id": "7", "name": "party", "animated": true}),
                "<a:party:7>",
            ),
            (json!({"id": "7", "name": null}), "<:_:7>"),
            (json!({"id": null, "name": ""}), "_"),
        ];
        for (emoji, text) in written {
            assert_eq!(emoji_text(&emoji), text, "{emoji}");
        }
    }
}

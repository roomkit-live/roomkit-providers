//! What the gateway hands on of a dispatch: a message, as Python's
//! `parse_discord_message` reads it, and a reaction, as Python's source
//! hands it to `on_event`.
//!
//! A message is read in two steps, as Python's source reads one: discord.py
//! makes its `Message` of the dispatch and of what the gateway made known
//! ([`DiscordMessage`]), then the source's parser reads that
//! ([`parse_discord_message`]). A host's own parser is handed the first.

use roomkit_core::model::{
    ChannelId, EventContent, InboundMessage, MediaContent, Metadata, TextContent,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::DiscordEvent;
use crate::json::{id_of, member};
use crate::numbers::python_int;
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
    /// The user who reacted: never the bot itself, whose reactions the
    /// gateway drops.
    pub user_id: String,
    /// The message reacted to.
    pub message_id: String,
    /// The channel of the message.
    pub channel_id: String,
}

/// What the gateway hands on of a `MESSAGE_REACTION_ADD` or
/// `MESSAGE_REACTION_REMOVE` dispatch, `data`: its reaction, unless the
/// bot made it, as `cache` names the bot. Python's source drops the bot's
/// own reactions, as its default parser drops the bot's own messages,
/// comparing the ids as integers.
pub(crate) fn handed_reaction(
    action: ReactionAction,
    data: &Value,
    cache: &Cache,
) -> Option<DiscordEvent> {
    let reaction = reaction(action, data);
    let bot = cache.bot_user_id.as_deref().and_then(python_int);
    let own = bot.is_some_and(|bot| python_int(&reaction.user_id) == Some(bot));
    (!own).then_some(DiscordEvent::Reaction(reaction))
}

/// The reaction a `MESSAGE_REACTION_ADD` or `MESSAGE_REACTION_REMOVE`
/// dispatch, `data`, carries.
fn reaction(action: ReactionAction, data: &Value) -> DiscordReaction {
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

/// A Discord message as Python's `parse_discord_message` reads it: the
/// attributes of discord.py's `Message` it reads, each as discord.py makes
/// it of the gateway's dispatch and of what the gateway made known. Its ids
/// are written in their decimal digits.
///
/// What a host's own parser is handed (Python's `parser`), once the
/// gateway hands its messages unparsed
/// ([`DiscordGateway::with_own_parser`]), and what
/// [`parse_discord_message`] reads.
///
/// [`DiscordGateway::with_own_parser`]: crate::DiscordGateway::with_own_parser
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscordMessage {
    /// The message's id: `message.id`.
    pub id: String,
    /// Its text, `""` where it has none: `message.content`.
    pub content: String,
    /// Who wrote it: `message.author`.
    pub author: MessageAuthor,
    /// The channel it was posted in: `message.channel`.
    pub channel: MessageChannel,
    /// The guild it was posted in, where the gateway knows it:
    /// `message.guild`, `None` in a direct message.
    pub guild: Option<MessageGuild>,
    /// Its attachments, in order: `message.attachments`.
    pub attachments: Vec<MessageAttachment>,
    /// What it answers, where it answers something: `message.reference`.
    pub reference: Option<MessageReference>,
}

/// Who wrote a message: discord.py's `message.author`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageAuthor {
    /// The user's id: `author.id`.
    pub id: Option<String>,
    /// The user's name: `author.name`.
    pub name: String,
    /// The name Discord shows: `author.display_name`, the member's
    /// nickname in a guild, else the user's global name, else the user's
    /// name.
    pub display_name: String,
    /// Whether the user is a bot: `author.bot`.
    pub bot: bool,
}

/// The channel a message was posted in: discord.py's `message.channel`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageChannel {
    /// The channel's id: `channel.id`.
    pub id: String,
    /// Its name, `""` where the gateway knows none: a guild's channel or
    /// thread the gateway made known has one, a direct message none.
    pub name: String,
}

/// The guild a message was posted in: discord.py's `message.guild`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageGuild {
    /// The guild's id: `guild.id`.
    pub id: String,
}

/// An attachment of a message: one of discord.py's `message.attachments`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageAttachment {
    /// Where it is downloaded from: `attachment.url`.
    pub url: String,
    /// Its media type, where Discord names one: `attachment.content_type`.
    pub content_type: Option<String>,
    /// Its file's name: `attachment.filename`.
    pub filename: Option<String>,
    /// Its size, in bytes: `attachment.size`.
    pub size: Option<u64>,
}

/// What a message answers: discord.py's `message.reference`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageReference {
    /// The message answered, where the reference names one:
    /// `reference.message_id`.
    pub message_id: Option<String>,
}

impl DiscordMessage {
    /// The message a `MESSAGE_CREATE` dispatch, `data`, brings, as
    /// discord.py makes its `Message`: its channel's name and its guild
    /// from `cache`, what the gateway made known.
    pub(crate) fn read(data: &Value, cache: &Cache) -> Self {
        let author = member(data, "author");
        let guild_id = id_of(member(data, "guild_id")).filter(|id| cache.has_guild(id));
        let channel_id = id_of(member(data, "channel_id")).unwrap_or_default();
        // A guild's channel, which discord.py resolves in the guild it knows.
        let known = guild_id.as_ref().and_then(|_| cache.channel(&channel_id));
        let channel_name = known.map(|channel| channel.name.clone());
        let attachments = member(data, "attachments").as_array();
        let reference = member(data, "message_reference");
        Self {
            id: id_of(member(data, "id")).unwrap_or_default(),
            content: text_of(member(data, "content")),
            author: MessageAuthor {
                id: id_of(member(author, "id")),
                name: text_of(member(author, "username")),
                display_name: display_name(data),
                bot: member(author, "bot") == true,
            },
            channel: MessageChannel {
                id: channel_id,
                name: channel_name.unwrap_or_default(),
            },
            guild: guild_id.map(|id| MessageGuild { id }),
            attachments: attachments
                .into_iter()
                .flatten()
                .map(MessageAttachment::read)
                .collect(),
            reference: reference.is_object().then(|| MessageReference {
                message_id: id_of(member(reference, "message_id")),
            }),
        }
    }
}

impl MessageAttachment {
    /// An attachment of a dispatch, as discord.py's `Attachment` reads it.
    fn read(attachment: &Value) -> Self {
        let text = |name: &str| member(attachment, name).as_str().map(str::to_owned);
        Self {
            url: text("url").unwrap_or_default(),
            content_type: text("content_type"),
            filename: text("filename"),
            size: member(attachment, "size").as_u64(),
        }
    }
}

/// A text of a dispatch, `""` where it holds none.
fn text_of(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

/// The author's name as discord.py's `display_name` gives it: the
/// member's nickname in a guild, else the user's global name, else the
/// user's name.
fn display_name(data: &Value) -> String {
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

/// Python's `parse_discord_message(message, channel_id, *, bot_user_id,
/// ignore_bots)`: the message a source emits of `message`, received on
/// the channel `channel_id`. `None` for the bot's own message (its author
/// is `bot_user_id`), another bot's where `ignore_bots` leaves them out,
/// and one that carries neither text nor an attachment with a URL.
///
/// Its content is the first attachment, where it has a URL, the text its
/// caption; else the text. Its metadata holds the guild's id (`""` in a
/// direct message), the channel's id and name, the author's name as
/// Discord shows it and whether the author is a bot, the message's id, and
/// every attachment's URL where it has more than one. The message it
/// answers is its `thread_id`.
///
/// ```
/// use roomkit_core::model::ChannelId;
/// use roomkit_providers_discord::{DiscordMessage, parse_discord_message};
///
/// let mut message = DiscordMessage::default();
/// message.id = "900".to_owned();
/// message.content = "hello".to_owned();
/// message.author.id = Some("7".to_owned());
/// let channel = ChannelId::new("discord").unwrap();
/// let read = parse_discord_message(&message, &channel, Some("1"), true).unwrap();
/// assert_eq!(read.sender_id, "7");
/// assert!(parse_discord_message(&message, &channel, Some("7"), true).is_none());
/// ```
#[must_use]
pub fn parse_discord_message(
    message: &DiscordMessage,
    channel_id: &ChannelId,
    bot_user_id: Option<&str>,
    ignore_bots: bool,
) -> Option<InboundMessage> {
    let author = &message.author;
    if bot_user_id.is_some() && author.id.as_deref() == bot_user_id {
        return None;
    }
    if ignore_bots && author.bot {
        return None;
    }
    let content = content_of(&message.content, &message.attachments)?;
    let mut read = InboundMessage::new(
        channel_id.clone(),
        author.id.clone().unwrap_or_default(),
        content,
    );
    let reference = message.reference.as_ref();
    let answered = reference.and_then(|reference| reference.message_id.clone());
    // Python's `str(ref_id) if ref_id else None`: discord.py reads the id
    // as an integer, and one of 0 answers no message.
    read.thread_id = answered.filter(|id| !id.trim_start_matches('0').is_empty());
    read.external_id = Some(message.id.clone());
    read.idempotency_key = Some(message.id.clone());
    read.metadata = metadata_of(message);
    Some(read)
}

/// How the gateway reads a message.
#[derive(Clone, Debug)]
pub(crate) struct Reader {
    /// The channel the messages arrive on: the source's `channel_id`.
    pub(crate) channel_id: ChannelId,
    /// Whether another bot's messages are left out.
    pub(crate) ignore_bots: bool,
    /// Whether each message is handed unparsed, for a host's own parser.
    pub(crate) own_parser: bool,
}

impl Reader {
    /// What the gateway hands on of a `MESSAGE_CREATE` dispatch, `data`,
    /// `cache` what it made known: the message unparsed for a host's own
    /// parser, else the message Python's default parser reads of it, if
    /// any.
    pub(crate) fn handed(&self, data: &Value, cache: &Cache) -> Option<DiscordEvent> {
        if self.own_parser {
            let message = DiscordMessage::read(data, cache);
            let bot_user_id = cache.bot_user_id.clone();
            return Some(DiscordEvent::Unparsed {
                message,
                bot_user_id,
            });
        }
        self.message(data, cache).map(DiscordEvent::Message)
    }

    /// The message a `MESSAGE_CREATE` dispatch, `data`, brings, as Python's
    /// source reads it through its default parser, `cache` what the
    /// gateway made known.
    pub(crate) fn message(&self, data: &Value, cache: &Cache) -> Option<InboundMessage> {
        let message = DiscordMessage::read(data, cache);
        let bot_user_id = cache.bot_user_id.as_deref();
        parse_discord_message(&message, &self.channel_id, bot_user_id, self.ignore_bots)
    }
}

/// The content of a message of `text` and `attachments`: the first
/// attachment, where it has a URL, its caption the text; else the text;
/// `None` where there is neither (Python's `_build_content`). An attachment
/// whose URL the core refuses drops the message, as Python's model refuses
/// it.
fn content_of(text: &str, attachments: &[MessageAttachment]) -> Option<EventContent> {
    let first = attachments.first().filter(|first| !first.url.is_empty());
    if let Some(attachment) = first {
        let mime = attachment.content_type.as_deref();
        let mime = mime.filter(|mime| !mime.is_empty());
        let mut media = match MediaContent::new(&attachment.url, mime.unwrap_or(UNTYPED)) {
            Ok(media) => media,
            Err(refused) => {
                tracing::warn!(%refused, "a Discord attachment the core refuses");
                return None;
            }
        };
        media.filename.clone_from(&attachment.filename);
        media.size_bytes = attachment.size;
        media.caption = (!text.is_empty()).then(|| text.to_owned());
        return Some(EventContent::Media(media));
    }
    (!text.is_empty()).then(|| EventContent::Text(TextContent::new(text)))
}

/// What Python's parser writes of a message in its metadata: its guild's
/// id, its channel's id and name, its author's name as Discord shows it,
/// whether the author is a bot, the message's id, and every attachment's
/// URL where it has more than one.
fn metadata_of(message: &DiscordMessage) -> Metadata {
    let (author, channel) = (&message.author, &message.channel);
    let guild_id = message.guild.as_ref().map(|guild| guild.id.clone());
    let author_name = if author.display_name.is_empty() {
        &author.name
    } else {
        &author.display_name
    };
    let mut metadata = Metadata::new();
    metadata.insert("guild_id".to_owned(), guild_id.unwrap_or_default().into());
    metadata.insert("channel_id".to_owned(), channel.id.clone().into());
    metadata.insert("channel_name".to_owned(), channel.name.clone().into());
    metadata.insert("author_name".to_owned(), author_name.clone().into());
    metadata.insert("author_bot".to_owned(), author.bot.into());
    metadata.insert("message_id".to_owned(), message.id.clone().into());
    if message.attachments.len() > 1 {
        let urls = message.attachments.iter();
        let urls = urls.map(|attachment| Value::from(attachment.url.clone()));
        metadata.insert("attachment_urls".to_owned(), Value::Array(urls.collect()));
    }
    metadata
}

#[cfg(test)]
mod tests {
    use roomkit_core::model::ChannelId;
    use serde_json::json;

    use super::{DiscordMessage, Reader, emoji_text, parse_discord_message};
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
            own_parser: false,
        };
        let data = json!({"id": "900", "guild_id": "100", "channel_id": "111", "content": "hi",
                          "author": {"id": "7", "username": "ann"}, "attachments": []});
        let message = reader.message(&data, &cache).unwrap();
        assert_eq!(message.metadata["guild_id"], "100");
        assert_eq!(message.metadata["channel_name"], "");
    }

    // A message is read as discord.py's `Message` holds it: the member's
    // nickname its author's display name, a reference's id as Discord
    // names it, 0 among them, which answers no message, and its
    // attachments in order, each as Discord names it.
    #[test]
    fn a_dispatch_is_read_as_discord_py_s_message() {
        let mut cache = Cache::default();
        cache.ready(&json!({"user": {"id": "1"}, "guilds": []}));
        let data = json!({"id": "900", "channel_id": "160", "content": "",
                          "author": {"id": "7", "username": "ann", "global_name": "Ann"},
                          "member": {"nick": "Annie"},
                          "message_reference": {"message_id": "0"},
                          "attachments": [{"url": "https://cdn/a.png", "size": 3},
                                          {"url": "https://cdn/b", "content_type": ""}]});
        let message = DiscordMessage::read(&data, &cache);
        let written = serde_json::to_value(&message).unwrap();
        assert_eq!(
            written,
            json!({"id": "900", "content": "",
                   "author": {"id": "7", "name": "ann", "display_name": "Annie", "bot": false},
                   "channel": {"id": "160", "name": ""}, "guild": null,
                   "attachments": [
                       {"url": "https://cdn/a.png", "content_type": null, "filename": null,
                        "size": 3},
                       {"url": "https://cdn/b", "content_type": "", "filename": null,
                        "size": null}],
                   "reference": {"message_id": "0"}})
        );
        let channel = ChannelId::new("discord").unwrap();
        let read = parse_discord_message(&message, &channel, Some("1"), true).unwrap();
        assert_eq!(read.thread_id, None);
        assert_eq!(read.metadata["author_name"], "Annie");
        assert_eq!(
            read.metadata["attachment_urls"].as_array().unwrap().len(),
            2
        );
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

//! The bot: Python's `DiscordBotProvider`, which sends a room's events and
//! the bot's reactions over Discord's REST API, beside the gateway it is
//! built over.

use std::sync::Arc;
use std::time::Instant;

use roomkit::ChannelError;
use roomkit::RoomKitError;
use roomkit::providers::discord::DiscordProvider;
use roomkit_ai::ProviderError;
use roomkit_core::model::{ProviderResult, RoomEvent};
use roomkit_core::rules::python_repr;
use roomkit_providers_client::delivery::{self, python_str, record_send_ms};
use roomkit_providers_client::failure::{MESSAGE_LIMIT, retryable_status, told};
use roomkit_providers_client::{Exit, Failure, multipart};
use serde_json::{Value, json};

use crate::gateway::DiscordGateway;
use crate::json::id_of;
use crate::numbers::{nonce, python_int, snowflake};
use crate::payload::{Body, Draft, media_in, undecodable, url_past_content};
use crate::rest::{Data, PROVIDER, Payload, Raised, Refusal, Rest, Route, Unanswered};
use crate::state::{GatewayStatus, Shared, takes_messages};

/// The name `RoomKit` knows the provider by, which its measures are written
/// under: Python's class.
const NAME: &str = "DiscordBotProvider";

/// The types of channel discord.py makes a channel of (its threaded channel
/// factory): a channel Discord answers of another type is no channel to it.
const CHANNEL_TYPES: [u64; 12] = [0, 1, 2, 3, 4, 5, 10, 11, 12, 13, 15, 16];

/// The bot over a [`DiscordGateway`]: Python's `DiscordBotProvider`. It
/// sends while the gateway is connected, and looks a channel up among
/// those the gateway made known before it asks Discord for it.
///
/// A text is sent as a message's content, a rich text as its embed, a media
/// as its file or its URL after its caption; a composite part by part, a
/// message each, in order. The result names the first message; a message
/// Discord refuses ends the send with its failure; a reply is the first
/// message's.
///
/// A send answers a result. Before any request: `discord_not_connected`
/// before the gateway is connected or once it is stopped or dropped,
/// `invalid_recipient` for a recipient that is no Discord id,
/// `invalid_media` for a `data:` URI that does not decode,
/// `media_url_too_long` for a media URL that alone passes the 2000
/// characters of a message's content (a composite's media alike). After the
/// lookup of a channel the gateway did not make known, before the send
/// where it did: `channel_not_found` for a channel Discord does not know
/// or does not let the bot read, `channel_not_messageable` for one that
/// takes no message (a category, a forum, a media channel),
/// `empty_message` for an event that carries nothing to send. Of the
/// lookup or the send: discord.py's words of any other refusal, and
/// aiohttp's of a request that got no answer where the client tells it
/// apart (`TimeoutError`, `Server disconnected`, `[Errno 104] Connection
/// reset by peer`, `Response payload is not completed: ...`), the client's
/// of a connection that cannot be made and of a body cut by a reset:
/// differences of words kept, the requests sent the same. A 429 that names
/// no `retry_after` is an error, as Python raises its `KeyError`. A
/// `channel_data.thread_id` that is no Discord id answers no message: the
/// message is sent on its own.
#[derive(Clone, Debug)]
pub struct DiscordBot {
    rest: Rest,
    shared: Arc<Shared>,
}

/// A channel a message goes to.
struct Target {
    id: String,
    /// Whether it takes a message: discord.py's class of it is a
    /// `Messageable`.
    messageable: bool,
}

/// What a send gave: its result, and the warning Python's provider logs of
/// a send Discord refused or that got no answer, in its words.
pub(crate) type Warned = (ProviderResult, Option<String>);

/// Where a send Discord refused, or that got no answer, failed: Python's
/// provider logs a warning of each, in its words.
#[derive(Clone, Copy)]
enum Stage {
    /// Discord was asked for the channel, which the gateway did not know.
    Lookup,
    /// Discord was sent the message.
    Send,
}

impl Stage {
    /// The warning Python's provider logs of a failure `said` says, `str()`
    /// of what discord.py or aiohttp raised: `""` for aiohttp's
    /// `TimeoutError`.
    fn warning(self, said: &str) -> String {
        match self {
            Self::Lookup => format!("Discord channel lookup failed: {said}"),
            Self::Send => format!("Discord send failed: {said}"),
        }
    }
}

impl DiscordBot {
    /// The bot of `gateway`'s token, which sends while `gateway` is
    /// connected.
    ///
    /// # Errors
    ///
    /// A client that could not be built, or a token that is no header
    /// value.
    pub fn new(gateway: &DiscordGateway) -> Result<Self, ProviderError> {
        let rest = Rest::new(&gateway.config().bot_token)
            .map_err(|failure| Exit::unbuilt(PROVIDER, &failure))?;
        Ok(Self {
            rest,
            shared: gateway.shared(),
        })
    }

    /// The bot a replay of recorded cases drives, outside this crate's
    /// tests: `gateway`'s, its requests sent to `fake`, a local fake of
    /// Discord's REST API, over plain HTTP; each answered within `read`;
    /// its clock at `clock`, seconds since 1970; its waits kept, which it
    /// gives back.
    ///
    /// # Errors
    ///
    /// A `fake` that is no loopback address, a client that could not be
    /// built, or a token that is no header value.
    #[cfg(feature = "replay")]
    #[doc(hidden)]
    pub fn replaying(
        gateway: &DiscordGateway,
        fake: std::net::SocketAddr,
        clock: f64,
        read: std::time::Duration,
    ) -> Result<(Self, roomkit_providers_client::ReplayWaits), ProviderError> {
        let built = Rest::reading_for(&gateway.config().bot_token, read);
        let replayed = built.and_then(|rest| rest.replaying(fake, clock));
        let (rest, waits) = replayed.map_err(|failure| Exit::unbuilt(PROVIDER, &failure))?;
        let shared = gateway.shared();
        Ok((Self { rest, shared }, waits))
    }

    /// Sends the requests to `address` instead, over plain HTTP: a test's
    /// fake of the server.
    #[cfg(test)]
    pub(crate) fn point_at(&mut self, address: std::net::SocketAddr) {
        self.rest.point_at(address);
    }

    /// The client the requests are sent on.
    #[cfg(test)]
    pub(crate) fn client_mut(&mut self) -> &mut roomkit_providers_client::Client {
        &mut self.rest.client
    }

    fn connected(&self) -> bool {
        self.shared.status() == GatewayStatus::Connected
    }

    /// [`send`](DiscordProvider::send), with the warning Python's provider
    /// logs of a send Discord refused or that got no answer, which this
    /// crate's `send` logs: for a host that logs it itself, where Python
    /// logs it.
    ///
    /// # Errors
    ///
    /// As [`send`](DiscordProvider::send).
    #[doc(hidden)]
    pub async fn send_warned(&self, event: &RoomEvent, to: &str) -> Result<Warned, ChannelError> {
        self.sent(event, to).await
    }

    /// Python's `send(event, to)`, with the warning it logs.
    async fn sent(&self, event: &RoomEvent, to: &str) -> Result<Warned, ChannelError> {
        if !self.connected() {
            return Ok((delivery::failed("discord_not_connected"), None));
        }
        let Some(channel_id) = snowflake(to) else {
            return Ok((delivery::final_refusal("invalid_recipient"), None));
        };
        let media = media_in(&event.content);
        if media.iter().any(|media| undecodable(media)) {
            return Ok((delivery::final_refusal("invalid_media"), None));
        }
        if media.iter().any(|media| url_past_content(media)) {
            return Ok((delivery::final_refusal("media_url_too_long"), None));
        }
        let target = match self.target(&channel_id).await {
            Ok(target) => target,
            Err(Looked::Raised(Raised::Refused(refusal)))
                if refusal.is_not_found_or_forbidden() =>
            {
                return Ok((delivery::final_refusal("channel_not_found"), None));
            }
            Err(looked) => return self.as_result(looked, Stage::Lookup),
        };
        if !target.messageable {
            return Ok((delivery::final_refusal("channel_not_messageable"), None));
        }
        let drafts = Draft::all_of(&event.content);
        if drafts.is_empty() {
            return Ok((delivery::final_refusal("empty_message"), None));
        }
        let mut reference = reference_of(event, &target);
        let mut sent = Vec::new();
        for draft in drafts {
            let id = match self
                .posted(&target, draft.body(reference.take(), &nonce()))
                .await?
            {
                Ok(id) => id,
                // A retry would send the messages before it again.
                Err((failed, warning)) => {
                    return Ok((delivery::partly_sent(failed, &sent), warning));
                }
            };
            sent.push(ProviderResult {
                provider_message_id: Some(id),
                ..ProviderResult::new(true)
            });
        }
        Ok((delivery::fully_sent(&sent), None))
    }

    /// Posts the message `body` to `target`: the id Discord gave it, or the
    /// failed result of a refusal or of a request that got no answer, which
    /// ends a send (Python's `_send_all`).
    async fn posted(
        &self,
        target: &Target,
        body: Body,
    ) -> Result<Result<String, Warned>, ChannelError> {
        let payload = payload_of(body)?;
        let started = Instant::now();
        let answered = self.rest.request(&Route::send(&target.id), &payload).await;
        let data = match answered {
            Ok(data) => data,
            Err(raised) => {
                return self.as_result(Looked::Raised(raised), Stage::Send).map(Err);
            }
        };
        let id = data
            .get("id")
            .and_then(id_of)
            .and_then(|id| python_int(&id));
        let Some(id) = id else {
            return Err(self.raised(Looked::Unread("the message sent")));
        };
        record_send_ms(NAME, started);
        Ok(Ok(id))
    }

    /// Python's `send_reaction(channel_id, message_id, emoji)`.
    async fn reacted(
        &self,
        channel_id: &str,
        message_id: &str,
        emoji: &str,
    ) -> Result<(), ChannelError> {
        let channel_id = discord_id(channel_id)?;
        let message_id = discord_id(message_id)?;
        if !self.connected() {
            return Ok(());
        }
        let target = self
            .target(&channel_id)
            .await
            .map_err(|looked| self.raised(looked))?;
        // A channel that takes no message drops the reaction, as RoomKit's
        // provider drops it.
        if !target.messageable {
            return Ok(());
        }
        let route = Route::message(&target.id, &message_id);
        let message = self.request(&route, &Payload::default()).await?;
        let answered_id = message
            .get("id")
            .and_then(id_of)
            .and_then(|id| python_int(&id));
        let message_id = answered_id.unwrap_or(message_id);
        let route = Route::reaction(&target.id, &message_id, emoji);
        let payload = Payload {
            content_type: Some("application/octet-stream".to_owned()),
            body: Some(Vec::new()),
        };
        self.request(&route, &payload).await?;
        Ok(())
    }

    /// The channel `channel_id`: the gateway's, else Discord's (Python's
    /// `client.get_channel(id) or await client.fetch_channel(id)`).
    async fn target(&self, channel_id: &str) -> Result<Target, Looked> {
        let known = self
            .shared
            .cache()
            .channel(channel_id)
            .map(|channel| Target {
                id: channel.id.clone(),
                messageable: channel.takes_messages(),
            });
        if let Some(target) = known {
            return Ok(target);
        }
        let route = Route::channel(channel_id);
        let data = self.rest.request(&route, &Payload::default()).await;
        let data = data.map_err(Looked::Raised)?;
        let kind = data.get("type").and_then(Value::as_u64);
        if !kind.is_some_and(|kind| CHANNEL_TYPES.contains(&kind)) {
            let kind = data
                .get("type")
                .map_or_else(|| "None".to_owned(), python_str);
            let id = data.get("id").map_or_else(|| "None".to_owned(), python_str);
            return Err(Looked::Invalid(format!(
                "Unknown channel type {kind} for channel ID {id}."
            )));
        }
        let id = data.get("id").and_then(id_of).and_then(|id| snowflake(&id));
        Ok(Target {
            id: id.unwrap_or_else(|| channel_id.to_owned()),
            messageable: takes_messages(kind),
        })
    }

    /// What Discord answered `route`, a reaction's request: what it raised
    /// as an error.
    async fn request(&self, route: &Route, payload: &Payload) -> Result<Data, ChannelError> {
        let answered = self.rest.request(route, payload).await;
        answered.map_err(|raised| self.raised(Looked::Raised(raised)))
    }

    /// A send's result of what discord.py raised at `stage`, with the
    /// warning Python logs of it: a `DiscordException` in its words,
    /// cleaned of the token; a request that got no answer in aiohttp's,
    /// the name of its class where it has none (Python's `_error_text`),
    /// which the warning leaves out. A refusal Discord answered declares
    /// whether a retry may mend it by its status, as Python's `_failed`;
    /// the others declare nothing. What else it raised is an error.
    fn as_result(&self, looked: Looked, stage: Stage) -> Result<Warned, ChannelError> {
        let (said, failed) = match looked {
            Looked::Raised(Raised::Refused(Refusal { said, status })) => {
                let said = self.rest.exit.out_of(&said);
                let failed = delivery::refused_with_status(status, delivery::failed(&*said));
                (said, failed)
            }
            Looked::Invalid(said) => {
                let said = self.rest.exit.out_of(&said);
                let failed = delivery::failed(&*said);
                (said, failed)
            }
            Looked::Raised(Raised::Unanswered(unanswered)) => {
                let failed = delivery::failed(unanswered.error());
                (unanswered.said, failed)
            }
            other @ (Looked::Raised(Raised::Unread(_)) | Looked::Unread(_)) => {
                return Err(self.raised(other));
            }
        };
        let warning = stage.warning(&said);
        Ok((failed, Some(warning)))
    }

    /// What discord.py raised, as an error.
    fn raised(&self, looked: Looked) -> ChannelError {
        let failure = match looked {
            Looked::Raised(
                Raised::Unanswered(Unanswered { failure, .. }) | Raised::Unread(failure),
            ) => failure,
            Looked::Raised(Raised::Refused(Refusal { status, said })) => {
                let retryable = retryable_status(status);
                Failure::said(vec![told(said, MESSAGE_LIMIT)], retryable, Some(status))
            }
            Looked::Invalid(said) => Failure::said(vec![told(said, MESSAGE_LIMIT)], false, None),
            Looked::Unread(what) => Failure::unreadable(what),
        };
        ChannelError::from(self.rest.exit.leave(&failure))
    }
}

/// What a request of the bot raised.
enum Looked {
    /// What the request raised.
    Raised(Raised),
    /// A channel of a type discord.py does not know: its `InvalidData`.
    Invalid(String),
    /// An answer of success the bot cannot read.
    Unread(&'static str),
}

/// The Discord id `text` writes, read as the recipient is
/// ([`snowflake`]): Python's `_discord_id`.
///
/// # Errors
///
/// `text` is no Discord id: Python's `ValueError`, in its words.
fn discord_id(text: &str) -> Result<String, ChannelError> {
    snowflake(text).ok_or_else(|| {
        let said = format!("not a Discord id: {}", python_repr(text));
        ChannelError::from(RoomKitError::Value(said))
    })
}

/// The message `event` answers, as discord.py writes its reference: the
/// event's `channel_data.thread_id`, read as the recipient is
/// ([`snowflake`]), in `target`. `None` where the event names none, or
/// names what is no Discord id: the message is sent on its own.
fn reference_of(event: &RoomEvent, target: &Target) -> Option<Value> {
    let thread_id = event.channel_data.thread_id.as_deref()?;
    let message_id: u64 = snowflake(thread_id)?.parse().ok()?;
    let channel_id: Value = target
        .id
        .parse::<u64>()
        .map_or_else(|_| target.id.clone().into(), Into::into);
    Some(json!({
        "type": 0,
        "message_id": message_id,
        "channel_id": channel_id,
        "fail_if_not_exists": false,
    }))
}

/// What aiohttp's `ValueError` says of a part header holding a control
/// character but a tab, which discord.py's form refuses before any request.
const FORBIDDEN_IN_HEADER: &str =
    "Forbidden control character detected in headers. Potential header injection attack.";

/// The request of a message's body: its form written as discord.py's
/// (aiohttp's, `quote_fields=False`) is, a file name holding a control
/// character but a tab refused with aiohttp's `ValueError`.
fn payload_of(body: Body) -> Result<Payload, ChannelError> {
    match body {
        Body::Json(text) => Ok(Payload {
            content_type: Some("application/json".to_owned()),
            body: Some(text.into_bytes()),
        }),
        Body::Multipart { payload_json, file } => {
            let parts = [
                // As discord.py's client (aiohttp) writes the document: a
                // text, with its media type.
                multipart::Part {
                    content_type: Some("text/plain; charset=utf-8".to_owned()),
                    ..multipart::Part::field("payload_json", payload_json)
                },
                multipart::Part::file(
                    "files[0]",
                    file.filename,
                    "application/octet-stream",
                    file.data,
                ),
            ];
            let (content_type, body) = multipart::encoded_with(&parts, multipart::Quoting::Aiohttp)
                .map_err(|_| {
                    ChannelError::from(RoomKitError::Value(FORBIDDEN_IN_HEADER.to_owned()))
                })?;
            Ok(Payload {
                content_type: Some(content_type),
                body: Some(body),
            })
        }
    }
}

impl DiscordProvider for DiscordBot {
    fn name(&self) -> &str {
        PROVIDER
    }

    /// Sends `event` to the Discord channel `to`: Python's `send(event,
    /// to)`. See [`DiscordBot`] for the results.
    async fn send(&self, event: &RoomEvent, to: &str) -> Result<ProviderResult, ChannelError> {
        let (sent, warning) = self.sent(event, to).await?;
        if let Some(warning) = warning {
            tracing::warn!("{warning}");
        }
        Ok(sent)
    }

    /// Adds the bot's reaction `emoji` to the message `message_id` of the
    /// channel `channel_id`: Python's `send_reaction`. Nothing before the
    /// gateway is connected, nor in a channel that takes no message (a
    /// category, a forum, a media channel), once it is found.
    ///
    /// # Errors
    ///
    /// A channel or a message id that is no Discord id, as Python's
    /// `ValueError` (`not a Discord id: '…'`), before the gateway is asked
    /// whether it is connected; Discord's refusal of the channel, the
    /// message or the reaction, in discord.py's words; a request that got
    /// no answer.
    async fn send_reaction(
        &self,
        channel_id: &str,
        message_id: &str,
        emoji: &str,
    ) -> Result<(), ChannelError> {
        self.reacted(channel_id, message_id, emoji).await
    }
}

#[cfg(test)]
mod tests {
    use roomkit::RoomKitError;
    use roomkit::providers::discord::DiscordProvider;
    use roomkit_ai::ProviderError;
    use roomkit_core::model::{ChannelId, EventContent, TextContent};
    use roomkit_providers_client::harness::discord::{self, GatewayFake, Session, event};
    use roomkit_providers_client::harness::fake::{Fake, Reply};
    use roomkit_providers_client::multipart;
    use serde_json::json;

    use super::{DiscordBot, FORBIDDEN_IN_HEADER, payload_of};
    use crate::payload::{Body, File};
    use crate::state::GatewayStatus;
    use crate::testing::answer;
    use crate::{DiscordConfig, DiscordGateway};

    const FIXTURE: &str = include_str!("../tests/fixtures/python_discord_cases.json");

    fn gateway() -> DiscordGateway {
        let channel = ChannelId::new("discord").unwrap();
        DiscordGateway::new(DiscordConfig::new("token"), channel)
            .with_guild_ready_timeout(crate::gateway::BURST_READY_WAIT)
    }

    fn hello() -> roomkit_core::model::RoomEvent {
        event(EventContent::Text(TextContent::new("hello")), None)
    }

    /// `gateway` made the text channel `id` known, in a guild READY
    /// announced.
    fn made_known(gateway: &DiscordGateway, id: &str) {
        let shared = gateway.shared();
        let mut cache = shared.cache();
        cache.ready(&json!({"user": {"id": "1"}, "guilds": [{"id": "100", "unavailable": true}]}));
        let channels = json!([{"id": id, "type": 0, "name": "general"}]);
        cache.guild_created(&json!({"id": "100", "channels": channels}));
    }

    // A file's name is written as discord.py's form (aiohttp's,
    // `quote_fields=False`) writes it: a quote and a backslash escaped with
    // a backslash, a tab as is. Any other control character is refused, in
    // aiohttp's words, before any request.
    #[test]
    fn a_file_name_is_written_as_discord_py_writes_it() {
        let payload = |filename: &str| {
            let file = File {
                filename: filename.to_owned(),
                data: b"x".to_vec(),
            };
            let payload_json = "{}".to_owned();
            payload_of(Body::Multipart { payload_json, file })
        };
        for (filename, written) in [
            ("a\"b.png", r#""a\"b.png""#),
            ("a\tb.png", "\"a\tb.png\""),
            ("a\\b.png", r#""a\\b.png""#),
            ("café;%22.png", r#""café;%22.png""#),
        ] {
            let payload = payload(filename).unwrap();
            let (body, content_type) = (payload.body.unwrap(), payload.content_type.unwrap());
            let parts = multipart::parsed(&body, &content_type).unwrap();
            assert_eq!(parts[1].filename.as_deref(), Some(written), "{filename:?}");
        }
        for filename in ["a\u{7f}b.png", "a\u{1b}b.png", "a\r\nb.png", "a\u{0}b.png"] {
            let refused = payload(filename).unwrap_err();
            let value = refused.downcast_ref::<RoomKitError>();
            assert!(
                matches!(value, Some(RoomKitError::Value(said)) if said == FORBIDDEN_IN_HEADER),
                "{filename:?}: {refused:?}"
            );
        }
    }

    // Python's send reads `data['retry_after']` of a 429 from Discord's
    // edge: one that names none raises `KeyError` out of send, which is no
    // `DiscordException` the provider answers a result for.
    #[tokio::test]
    async fn a_429_that_names_no_retry_after_is_an_error_out_of_send() {
        let limited = json!({"message": "You are being rate limited.", "global": false});
        let replies = vec![
            answer(200, &[], &json!({"id": "123", "type": 0})),
            answer(429, &[("via", "1.1 google")], &limited),
        ];
        let fake = Fake::serving(replies).await;
        let gateway = gateway();
        gateway.shared().set_status(GatewayStatus::Connected);
        let mut bot = DiscordBot::new(&gateway).unwrap();
        bot.point_at(fake.address);
        let sent = DiscordProvider::send(&bot, &hello(), "123").await;
        assert!(sent.is_err(), "a result for Python's KeyError: {sent:?}");
        assert_eq!(fake.seen().len(), 2, "the 429 is not tried again");
    }

    // A send Discord refuses is a failed result in discord.py's words, and
    // the warning Python's provider logs of it: of the channel's lookup, or
    // of the message's send.
    #[tokio::test]
    async fn a_refused_send_warns_in_python_s_words() {
        let missing = json!({"message": "Missing Permissions", "code": 50013});
        let invalid = json!({"message": "Invalid Form Body", "code": 50035});
        let cases = [
            (
                vec![
                    answer(200, &[], &json!({"id": "123", "type": 0})),
                    answer(403, &[], &missing),
                ],
                "Discord send failed: 403 Forbidden (error code: 50013): Missing Permissions",
            ),
            (
                vec![answer(400, &[], &invalid)],
                "Discord channel lookup failed: 400 Bad Request (error code: 50035): \
                 Invalid Form Body",
            ),
        ];
        for (replies, warned) in cases {
            let fake = Fake::serving(replies).await;
            let gateway = gateway();
            gateway.shared().set_status(GatewayStatus::Connected);
            let mut bot = DiscordBot::new(&gateway).unwrap();
            bot.point_at(fake.address);
            let (sent, warning) = bot.send_warned(&hello(), "123").await.unwrap();
            let said = warned.split_once(": ").unwrap().1;
            assert_eq!(sent.error.as_deref(), Some(said));
            assert_eq!(warning.as_deref(), Some(warned));
        }
    }

    // Python's `_failed` declares a refused send retryable by its status,
    // the rule every provider shares: a conflict or a timeout Discord
    // answered may pass on a retry, as a rate limit or a server error.
    #[tokio::test]
    async fn a_refused_send_is_declared_retryable_by_its_status() {
        let cases = [
            (408, true),
            (409, true),
            (503, true),
            (403, false),
            (404, false),
        ];
        for (status, retryable) in cases {
            let said = json!({"message": "refused", "code": 0});
            let replies = vec![
                answer(200, &[], &json!({"id": "123", "type": 0})),
                answer(status, &[], &said),
            ];
            let fake = Fake::serving(replies).await;
            let gateway = gateway();
            gateway.shared().set_status(GatewayStatus::Connected);
            let mut bot = DiscordBot::new(&gateway).unwrap();
            bot.point_at(fake.address);
            let sent = DiscordProvider::send(&bot, &hello(), "123").await.unwrap();
            assert_eq!(sent.metadata["retryable"], json!(retryable), "{status}");
        }
    }

    // A reaction Discord refuses is an error retryable by the same rule.
    #[tokio::test]
    async fn a_refused_reaction_is_an_error_retryable_by_its_status() {
        for (status, retryable) in [(408, true), (409, true), (403, false)] {
            let said = json!({"message": "refused", "code": 0});
            let fake = Fake::serving(vec![answer(status, &[], &said)]).await;
            let gateway = gateway();
            gateway.shared().set_status(GatewayStatus::Connected);
            let mut bot = DiscordBot::new(&gateway).unwrap();
            bot.point_at(fake.address);
            let raised = bot.send_reaction("123", "456", "👍").await.unwrap_err();
            let error = raised.downcast_ref::<ProviderError>().unwrap();
            assert_eq!(error.retryable, retryable, "{status}");
        }
    }

    // A send that got no answer is a failed result in aiohttp's words, and
    // the warning Python's provider logs of it, of the channel's lookup or
    // of the message's send: a connection lost once the request was read
    // (the lookup, a GET, sent once more, as aiohttp sends it), and one
    // that cannot be made, in the client's words.
    #[tokio::test]
    async fn a_send_that_got_no_answer_warns_in_python_s_words() {
        let lost = "Server disconnected";
        let unmade = "the connection to the provider failed";
        // A port bound and not listening, held to the test's end: a
        // connection to it is refused, and no other test's fake takes it.
        let unlistened = tokio::net::TcpSocket::new_v4().unwrap();
        unlistened.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let nowhere = unlistened.local_addr().unwrap();
        let cases = [
            (vec![Reply::Refused], true, 1, "Discord send failed", lost),
            (
                vec![Reply::Refused; 2],
                false,
                2,
                "Discord channel lookup failed",
                lost,
            ),
            (Vec::new(), true, 0, "Discord send failed", unmade),
            (
                Vec::new(),
                false,
                0,
                "Discord channel lookup failed",
                unmade,
            ),
        ];
        for (replies, known, asked, stage, said) in cases {
            let fake = Fake::serving(replies.clone()).await;
            let gateway = gateway();
            gateway.shared().set_status(GatewayStatus::Connected);
            if known {
                made_known(&gateway, "123");
            }
            let mut bot = DiscordBot::new(&gateway).unwrap();
            bot.point_at(if replies.is_empty() {
                nowhere
            } else {
                fake.address
            });
            let (sent, warning) = bot.send_warned(&hello(), "123").await.unwrap();
            assert_eq!(sent.error.as_deref(), Some(said), "{stage}");
            assert_eq!(warning, Some(format!("{stage}: {said}")));
            assert_eq!(fake.seen().len(), asked, "{stage}: {said}");
        }
    }

    // A bot built over a gateway that is dropped sends nothing more, as one
    // whose gateway is stopped: Python's source closes its client.
    #[tokio::test]
    async fn a_bot_whose_gateway_is_dropped_sends_nothing() {
        let fixture = discord::read(FIXTURE);
        let made_known = &fixture.case("a_text").config["gateway"];
        let session = GatewayFake::serving(&Session::of(FIXTURE), made_known);
        let mut gateway = gateway();
        gateway.connect_to(session.url());
        let _events = gateway.start().unwrap();
        assert!(gateway.wait_until_connected().await);
        let rest = Fake::serving(Vec::new()).await;
        let mut bot = DiscordBot::new(&gateway).unwrap();
        bot.point_at(rest.address);
        drop(gateway);
        let sent = DiscordProvider::send(&bot, &hello(), "123").await.unwrap();
        assert_eq!(sent.error.as_deref(), Some("discord_not_connected"));
        assert!(
            rest.seen().is_empty(),
            "the bot sent once its gateway was dropped"
        );
    }
}

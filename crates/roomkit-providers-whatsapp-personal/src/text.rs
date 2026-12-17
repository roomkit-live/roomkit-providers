//! A linked session may opt into text before login. The SDK drains pending
//! messages during startup, before `wait_for_session_ready` returns.
mod buttons;
mod context;
mod interaction;
mod media;
mod voice;

pub use media::PendingMedia;

pub use buttons::ButtonAction;
use buttons::{Buttons, Cards};
pub use context::GroupContext;
use context::{GroupReplies, Quote, Quotes};
use interaction::{ActivePoll, Interaction, ReactionTarget};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, OnceLock, Weak},
    time::Duration,
};

use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, oneshot},
    time::timeout,
};
use tokio_util::sync::CancellationToken;
use whatsapp_rust::{
    NodeFilter,
    async_channel::{self, Receiver, Sender},
    prelude::{
        Client, Event, EventHandler, EventInterest, EventKind, InboundMessage, Jid,
        MessageBuilderExt, SendOptions, SendRequest, Server,
    },
    wacore::types::message::EditAttribute,
    waproto::whatsapp::Message,
};

use crate::{Error, Worker, destination};

fn digits(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit())
}

pub(super) fn group_address(value: &str) -> Option<Jid> {
    let id = value.strip_suffix("@g.us")?;
    // Legacy groups have a creator and timestamp separated by a hyphen.
    let valid = digits(id)
        || id
            .split_once('-')
            .is_some_and(|(a, b)| digits(a) && digits(b));
    valid.then(|| Jid::group(id))
}

// Protocol participants and mentions must use a user JID, never a bare number.
pub(super) fn user_address(value: &str) -> Option<Jid> {
    if !value.ends_with("@lid") && !value.ends_with("@s.whatsapp.net") {
        return None;
    }
    address(value, false)
}

// Only user and group addresses. Never let a device, status, broadcast list
// or plaintext newsletter through the general SDK send entry point.
fn address(value: &str, groups: bool) -> Option<Jid> {
    if let Some(id) = value.strip_suffix("@lid") {
        return digits(id).then(|| Jid::lid(id));
    }
    if groups && value.ends_with("@g.us") {
        return group_address(value);
    }
    if value.starts_with('+') {
        return destination(value);
    }
    let phone = value.strip_suffix("@s.whatsapp.net").unwrap_or(value);
    destination(&format!("+{phone}"))
}

pub(super) fn sender_id(sender: &Jid, alt: Option<&Jid>) -> Option<String> {
    if sender.is_pn() {
        let number = format!("+{}", sender.user);
        destination(&number)?;
        return Some(number);
    }
    if !sender.is_lid() || !digits(&sender.user) {
        return None;
    }
    // A LID's digits are never a telephone number.
    if let Some(pn) = alt.filter(|jid| jid.is_pn()) {
        return sender_id(pn, None);
    }
    Some(sender.to_non_ad().to_string())
}

/// Select which incoming messages enter the linked device's inbox.
#[derive(Clone, Copy, Debug, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Independent opt-ins shared with the Python source, all off by default"
)]
pub struct TextOptions {
    /// Enable group chats for both receiving and sending.
    pub groups: bool,
    /// Ignore messages marked offline by `WhatsApp`, including on reconnection.
    pub live_only: bool,
    /// Also receive the linked account's notes to itself from other devices.
    pub self_chat: bool,
    /// With groups enabled, also receive group texts from our other devices.
    pub own_group_messages: bool,
    /// Announce live group photos and voice notes for explicit download.
    pub group_media: bool,
    /// Announce live incoming one-to-one photos and voice notes, excluding self-chat.
    pub private_media: bool,
}

/// A received text with its original routing information.
pub struct IncomingText {
    /// Normalized sender identifier.
    pub sender_id: String,
    /// Original sender address.
    pub raw_jid: String,
    /// Address to reply to.
    pub chat_jid: String,
    /// Whether the chat is a group.
    pub is_group: bool,
    /// Native mentions and quote information for group texts.
    pub group_context: GroupContext,
    /// A verified note to self or group text from another device on this account.
    pub is_from_me: bool,
    /// Whether `WhatsApp` delivered the message from its offline queue.
    pub is_offline: bool,
    /// `WhatsApp` message identifier.
    pub message_id: String,
    /// Original question ID if this text represents a verified single choice.
    pub poll_id: Option<String>,
    /// Original card ID and the locally stored callback data for a reply button.
    pub button_reply: Option<(String, String)>,
    /// Message time in Unix seconds.
    pub timestamp: i64,
    /// Sender-provided display name.
    pub push_name: String,
    /// Plain text or photo caption. Empty for a voice note.
    pub body: String,
    media: Option<Arc<media::Media>>,
}

impl std::fmt::Debug for IncomingText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IncomingText")
            .field("is_group", &self.is_group)
            .finish_non_exhaustive()
    }
}

fn incoming(item: &InboundMessage, inbox: &Inbox) -> Option<IncomingText> {
    let info = &item.info;
    let src = &info.source;
    let chat = src.chat.to_non_ad();
    let is_group = chat.server == Server::Group;
    if info.is_status_stanza
        || info.id.is_empty()
        || src.is_group != is_group
        || src.broadcast_list_owner.is_some()
        || !matches!(info.edit, EditAttribute::Empty)
        || item.edit_origin.is_some()
        || item.comment_target.is_some()
        || address(&chat.to_string(), inbox.options.groups).as_ref() != Some(&chat)
    {
        return None;
    }
    let sender = src.sender.to_non_ad();
    let sender_id = if src.is_from_me {
        inbox.self_sender(item)?
    } else {
        if !is_group
            && chat != sender
            && !src
                .sender_alt
                .as_ref()
                .is_some_and(|alt| alt.to_non_ad() == chat)
        {
            return None;
        }
        sender_id(&sender, src.sender_alt.as_ref())?
    };
    // The SDK unwraps device-sent copies. Only unwrap disappearing text here.
    let envelope = &item.message;
    let msg = envelope
        .ephemeral_message
        .as_option()
        .and_then(|wrapper| wrapper.message.as_option())
        .unwrap_or(envelope);
    let mut media = None;
    let mut button_reply = None;
    let (poll_id, body) = if msg.interactive_response_message.is_set()
        || msg.buttons_response_message.is_set()
        || msg.template_button_reply_message.is_set()
    {
        if is_group || info.is_offline {
            return None;
        }
        let identity = address(&sender_id, false)?;
        let (label, reply) = inbox.cards.select(msg, &identity, &chat)?;
        button_reply = Some(reply);
        (None, label)
    } else if let Some(vote) = msg.poll_update_message.as_option() {
        if is_group || !src.is_from_me || info.is_offline {
            return None;
        }
        let client = inbox.client.get()?.upgrade()?;
        let (id, choice) = inbox.poll.answer(vote, &client)?;
        (Some(id), choice)
    } else if msg.image_message.is_set() || msg.audio_message.is_set() {
        let enabled = if is_group {
            inbox.options.group_media
        } else {
            inbox.options.private_media && !src.is_from_me
        };
        if !enabled || info.is_offline || envelope.ephemeral_message.is_set() {
            return None;
        }
        let (attachment, caption) = media::Media::parse(msg)?;
        media = Some(Arc::new(attachment));
        (None, caption)
    } else {
        let text = msg
            .conversation
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| msg.extended_text_message.as_option()?.text.as_deref())?;
        (None, text.to_owned())
    };
    if media.is_none() && body.trim().is_empty() {
        return None;
    }
    Some(IncomingText {
        sender_id,
        raw_jid: sender.to_string(),
        chat_jid: chat.to_string(),
        is_group,
        group_context: if is_group {
            inbox.group_context(msg, &chat)
        } else {
            GroupContext::default()
        },
        is_from_me: src.is_from_me,
        is_offline: info.is_offline,
        message_id: info.id.to_string(),
        timestamp: info.timestamp.as_secs(),
        push_name: info.push_name.to_string(),
        poll_id,
        button_reply,
        media,
        body,
    })
}

pub(super) struct Inbox {
    offers: Arc<crate::incoming::Offers>,
    line_slot: Arc<Semaphore>,
    client: Arc<OnceLock<Weak<Client>>>,
    options: TextOptions,
    incoming: Sender<IncomingText>,
    sent: Mutex<VecDeque<String>>,
    group_replies: GroupReplies,
    poll: ActivePoll,
    cards: Cards,
}

impl Inbox {
    fn self_sender(&self, item: &InboundMessage) -> Option<String> {
        let src = &item.info.source;
        if src.is_group {
            // The SDK uses the group as chat and the participant as sender.
            // A direct-chat recipient must never pass through this branch.
            if !self.options.groups
                || !self.options.own_group_messages
                || src.recipient.is_some()
                || src.recipient_alt.is_some()
            {
                return None;
            }
        } else if !self.options.self_chat {
            return None;
        }
        let client = self.client.get()?.upgrade()?;
        let phone = client.pn()?;
        // The primary phone uses device 0. Check the originating device before
        // normalizing the JID, and suppress even bare-JID copies of our sends.
        if src.sender.device == phone.device
            || self
                .sent
                .lock()
                .ok()?
                .iter()
                .any(|id| id == item.info.id.as_str())
        {
            return None;
        }
        let pn = phone.to_non_ad();
        let lid = client.lid().map(|jid| jid.to_non_ad());
        let own = |jid: &Jid| {
            let bare = jid.to_non_ad();
            bare == pn || lid.as_ref() == Some(&bare)
        };
        // is_from_me also marks outgoing copies to *other* chats. Never infer
        // ownership from the digits of a LID or a peer-supplied alternate.
        if !own(&src.sender) {
            return None;
        }
        if !src.is_group
            && std::iter::once(&src.chat)
                .chain(&src.recipient)
                .chain(&src.recipient_alt)
                .any(|jid| !own(jid))
        {
            return None;
        }
        sender_id(&pn, None)
    }

    fn remember_send(&self, id: &str) {
        if self.options.self_chat || self.options.own_group_messages {
            let mut sent = self
                .sent
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if sent.len() == 256 {
                sent.pop_front();
            }
            sent.push_back(id.to_owned());
        }
    }
}

impl EventHandler for Inbox {
    fn interest(&self) -> EventInterest {
        EventInterest::of(&[
            EventKind::Messages,
            EventKind::IncomingCall,
            EventKind::CallEndedElsewhere,
            EventKind::MissedCall,
            EventKind::Disconnected,
        ])
    }

    fn handle_event(&self, event: Arc<Event>) {
        let Event::Messages(batch) = event.as_ref() else {
            self.offers
                .observe(&event, self.line_slot.available_permits() == 0);
            return;
        };
        for item in batch {
            // Batch origin describes how the SDK grouped deliveries. Only the
            // per-message flag tells us whether WhatsApp queued this text.
            if self.options.live_only && item.info.is_offline {
                continue;
            }
            if let Some(text) = incoming(item, self)
                && self.incoming.try_send(text).is_err()
            {
                // Never stall the SDK event loop. Report overload once the
                // source has consumed the messages that fit.
                self.incoming.close();
                return;
            }
        }
    }
}

type Outcome = (&'static str, Option<String>);

/// A submitted text or chat state awaiting its result.
#[derive(Debug)]
pub struct PendingText {
    result: Mutex<oneshot::Receiver<Outcome>>,
    typing_route: Option<Arc<OnceLock<&'static str>>>,
}

impl PendingText {
    /// Take the result and optional message ID once available.
    pub fn poll(&self) -> Option<Outcome> {
        match self
            .result
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .try_recv()
        {
            Ok(result) => Some(result),
            Err(oneshot::error::TryRecvError::Empty) => None,
            Err(oneshot::error::TryRecvError::Closed) => Some(("unconfirmed", None)),
        }
    }

    /// Cancel pending work without retrying an in-flight send.
    pub fn cancel(&self) {
        self.result
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .close();
    }

    /// Address family used by a typing update, without any recipient identifier.
    pub fn typing_route(&self) -> Option<&'static str> {
        self.typing_route.as_ref()?.get().copied()
    }
}

pub(super) struct Request {
    content: Outgoing,
    result: oneshot::Sender<Outcome>,
}

enum Outgoing {
    Message(Jid, Body),
    Interaction(Interaction),
}

enum Body {
    Text(String),
    Reply(Quote, String),
    Buttons(Buttons),
    Voice(voice::Voice),
}

impl Request {
    pub(super) fn new(to: Jid, body: String) -> Result<(Self, PendingText), Error> {
        if body.trim().is_empty() {
            return Err(Error::Invalid("Empty WhatsApp message"));
        }
        Ok(Self::prepare(Outgoing::Message(to, Body::Text(body))))
    }

    fn prepare(content: Outgoing) -> (Self, PendingText) {
        let (result, rx) = oneshot::channel();
        (
            Self { content, result },
            PendingText {
                result: Mutex::new(rx),
                typing_route: None,
            },
        )
    }

    pub(super) async fn dispatch(
        self,
        client: &Client,
        account: &str,
        stop: &CancellationToken,
        inbox: Option<&Inbox>,
    ) {
        let Self {
            content,
            mut result,
        } = self;
        let deadline = Duration::from_secs(30);
        let operation = async {
            match content {
                Outgoing::Message(to, body) => {
                    send(client, account, &to, body, deadline, inbox).await
                }
                Outgoing::Interaction(action) => {
                    let Some(inbox) = inbox else {
                        return ("unavailable", None);
                    };
                    timeout(deadline, Box::pin(action.send(client, inbox)))
                        .await
                        .unwrap_or(("unconfirmed", None))
                }
            }
        };
        let outcome =
            if client.is_session_ready() && client.pn().is_some_and(|pn| pn.user == account) {
                tokio::select! {
                    biased;
                    () = stop.cancelled() => return,
                    () = result.closed() => return,
                    outcome = operation => outcome,
                }
            } else {
                ("unavailable", None)
            };
        drop(result.send(outcome));
    }
}

async fn send(
    client: &Client,
    account: &str,
    to: &Jid,
    body: Body,
    deadline: Duration,
    inbox: Option<&Inbox>,
) -> Outcome {
    let message_id = client.generate_message_id();
    let id = message_id.to_string();
    let (message, options) = match body {
        Body::Text(text) => (Message::text(text), None),
        Body::Voice(note) => {
            let Ok(Some(message)) =
                timeout(Duration::from_secs(25), Box::pin(note.upload(client))).await
            else {
                return ("upload_failed", None);
            };
            if !client.is_session_ready() || client.pn().is_none_or(|pn| pn.user != account) {
                return ("unavailable", None);
            }
            (message, None)
        }
        Body::Reply(quote, text) => (quote.reply(text), None),
        Body::Buttons(buttons) => {
            let (message, options) = buttons.encode(&id);
            (message, Some(options))
        }
    };
    if let Some(inbox) = inbox {
        // An echo can arrive before the ACK, even if the caller later times out.
        inbox.remember_send(&id);
    }
    // Subscribe before the write. An ACK may arrive before send() returns.
    let ack = client.wait_for_node(
        NodeFilter::tag("ack")
            .attr("class", "message")
            .attr("id", &id),
    );
    let request = SendRequest::new(to, message)
        .with_options(SendOptions::default().with_message_id(message_id));
    let attempt = async {
        let Ok(sent) = client.send(request).await else {
            return "send_failed";
        };
        let Ok(node) = ack.await else {
            return "unconfirmed";
        };
        if node.get_attr("error").is_some()
            || node.get_attr("code").is_some()
            || node.get_optional_child("error").is_some()
            || node.attrs().optional_string("type").as_deref() == Some("error")
        {
            return "rejected";
        }
        if let Some(inbox) = inbox {
            if to.server == Server::Group {
                inbox.group_replies.remember(to, &id);
            } else if let Some(options) = options {
                inbox.cards.remember(id.clone(), to.clone(), options);
            }
        }
        if sent
            .recipient_fanout
            .is_some_and(|fanout| fanout.is_partial())
        {
            "acknowledged_partial"
        } else {
            "acknowledged"
        }
    };
    let status = timeout(deadline, attempt).await.unwrap_or("unconfirmed");
    (status, Some(id))
}

pub(super) struct Endpoint {
    pub(super) offers: Arc<crate::incoming::Offers>,
    groups: bool,
    quotes: Quotes,
    private_media: Quotes,
    private_texts: Quotes,
    downloads: Sender<media::Request>,
    self_chat: bool,
    client: Arc<OnceLock<Weak<Client>>>,
    incoming: Receiver<IncomingText>,
    requests: Sender<Request>,
    typing: Sender<Typing>,
    line_slot: Arc<Semaphore>,
    lines: Sender<(Worker, OwnedSemaphorePermit)>,
}

pub(super) struct Service {
    pub(super) inbox: Arc<Inbox>,
    requests: Receiver<Request>,
    downloads: Receiver<media::Request>,
    typing: Receiver<Typing>,
    lines: Receiver<(Worker, OwnedSemaphorePermit)>,
}

enum Activity {
    Typing,
    Recording,
    Paused,
}

struct Typing {
    to: Jid,
    activity: Activity,
    route: Arc<OnceLock<&'static str>>,
    result: oneshot::Sender<Outcome>,
}

// Client::send resolves a phone number before building a direct message.
// Chatstate::send writes its JID verbatim. Follow the SDK's account migration
// flag and known aliases without issuing a contact lookup on each refresh.
async fn typing_target(client: &Client, account: &str, to: Jid) -> Jid {
    if !to.is_pn() || !client.is_lid_migrated().await {
        return to;
    }
    if to.user == account {
        // A note to self must never be redirected by a contact mapping.
        return client.lid().map_or(to, |lid| lid.to_non_ad());
    }
    if let Ok(Some(entry)) = client.get_lid_pn_entry(&to).await
        && entry.phone_number.as_ref() == to.user.as_str()
        && digits(&entry.lid)
    {
        return Jid::lid(entry.lid.as_ref());
    }
    to
}

impl Typing {
    async fn dispatch(self, client: &Client, account: &str) {
        let Self {
            to,
            activity,
            route,
            mut result,
        } = self;
        if !client.is_session_ready() || client.pn().is_none_or(|pn| pn.user != account) {
            drop(result.send(("unavailable", None)));
            return;
        }
        let state = client.chatstate();
        let write = async {
            let to = typing_target(client, account, to).await;
            let _ = route.set(if to.is_lid() {
                "lid"
            } else if to.is_pn() {
                "pn"
            } else {
                "group"
            });
            match activity {
                Activity::Typing => state.send_composing(&to).await,
                Activity::Recording => state.send_recording(&to).await,
                Activity::Paused => state.send_paused(&to).await,
            }
        };
        tokio::select! {
            biased;
            () = result.closed() => (),
            outcome = timeout(Duration::from_millis(500), write) => {
                let status = match outcome {
                    Ok(Ok(())) => "sent",
                    Ok(Err(_)) => "send_failed",
                    Err(_) => "timeout",
                };
                drop(result.send((status, None)));
            }
        }
    }
}

pub(super) fn open(options: TextOptions) -> (Endpoint, Service) {
    let (tx, incoming) = async_channel::bounded(256);
    let (requests, rx) = async_channel::bounded(8);
    let (downloads, attachments) = async_channel::bounded(4);
    let (typing, states) = async_channel::bounded(8);
    let (lines, calls) = async_channel::bounded(1);
    let offers = Arc::new(crate::incoming::Offers::default());
    let line_slot = Arc::new(Semaphore::new(1));
    let client = Arc::new(OnceLock::new());
    (
        Endpoint {
            groups: options.groups,
            quotes: Quotes::default(),
            private_media: Quotes::default(),
            private_texts: Quotes::default(),
            downloads,
            self_chat: options.self_chat,
            client: Arc::clone(&client),
            incoming,
            requests,
            typing,
            offers: Arc::clone(&offers),
            line_slot: Arc::clone(&line_slot),
            lines,
        },
        Service {
            inbox: Arc::new(Inbox {
                offers,
                line_slot,
                client,
                options,
                incoming: tx,
                sent: Mutex::default(),
                group_replies: GroupReplies::default(),
                poll: ActivePoll::default(),
                cards: Cards::default(),
            }),
            requests: rx,
            downloads: attachments,
            typing: states,
            lines: calls,
        },
    )
}

impl Endpoint {
    pub(super) fn line_busy(&self) -> bool {
        self.line_slot.available_permits() == 0
    }

    pub(super) fn lend(&self, worker: Worker) -> Result<(), Error> {
        // Keep the linked-device exclusion for callers. A second approval
        // must not turn into a delayed dial when the first call ends.
        let permit = Arc::clone(&self.line_slot)
            .try_acquire_owned()
            .map_err(|_| Error::Unavailable("WhatsApp line in use"))?;
        self.lines
            .try_send((worker, permit))
            .map_err(|_| Error::Unavailable("WhatsApp line unavailable"))
    }

    pub(super) fn ready(&self, account: &str) -> bool {
        self.client
            .get()
            .and_then(Weak::upgrade)
            .is_some_and(|client| {
                client.is_session_ready() && client.pn().is_some_and(|pn| pn.user == account)
            })
    }

    pub(super) fn read(&self) -> Result<Option<IncomingText>, Error> {
        match self.incoming.try_recv() {
            Ok(text) => {
                if text.is_group {
                    self.quotes.remember(&text);
                } else if !text.is_from_me
                    && !text.is_offline
                    && text.button_reply.is_none()
                    && text.poll_id.is_none()
                {
                    if text.media.is_some() {
                        self.private_media.remember(&text);
                    } else {
                        self.private_texts.remember(&text);
                    }
                }
                Ok(Some(text))
            }
            Err(async_channel::TryRecvError::Empty) => Ok(None),
            Err(async_channel::TryRecvError::Closed) => {
                Err(Error::Unavailable("WhatsApp inbox interrupted"))
            }
        }
    }

    pub(super) fn submit(&self, recipient: &str, body: String) -> Result<PendingText, Error> {
        let to =
            address(recipient, self.groups).ok_or(Error::Invalid("Invalid WhatsApp recipient"))?;
        let (request, pending) = Request::new(to, body)?;
        self.enqueue(request, pending)
    }

    pub(super) fn voice_note(
        &self,
        recipient: &str,
        pcm: &[u8],
        rate: u32,
    ) -> Result<PendingText, Error> {
        let to = address(recipient, false).ok_or(Error::Invalid("Invalid private recipient"))?;
        let note = voice::Voice::new(pcm, rate)?;
        let (request, pending) = Request::prepare(Outgoing::Message(to, Body::Voice(note)));
        self.enqueue(request, pending)
    }

    pub(super) fn reply(
        &self,
        chat: &str,
        sender: &str,
        id: &str,
        body: String,
    ) -> Result<PendingText, Error> {
        let (to, quote) = self.group_quote(chat, sender, id)?;
        if body.trim().is_empty() {
            return Err(Error::Invalid("Empty WhatsApp message"));
        }
        let (request, pending) = Request::prepare(Outgoing::Message(to, Body::Reply(quote, body)));
        self.enqueue(request, pending)
    }

    fn group_quote(&self, chat: &str, sender: &str, id: &str) -> Result<(Jid, Quote), Error> {
        let to = group_address(chat)
            .filter(|_| self.groups)
            .ok_or(Error::Invalid("Invalid WhatsApp group"))?;
        let quote = self
            .quotes
            .find(chat, sender, id)
            .ok_or(Error::Invalid("Unknown WhatsApp quote"))?;
        Ok((to, quote))
    }

    pub(super) fn react_to_group(
        &self,
        chat: &str,
        sender: &str,
        id: &str,
        emoji: String,
    ) -> Result<PendingText, Error> {
        let (chat, quote) = self.group_quote(chat, sender, id)?;
        self.react_to_message(chat, sender, id, emoji, quote.from_me)
    }

    pub(super) fn react_to_private(
        &self,
        chat: &str,
        sender: &str,
        id: &str,
        emoji: String,
    ) -> Result<PendingText, Error> {
        // A number and its LID may differ. Only use the pair authenticated by
        // the SDK and read in this session, never a caller-supplied recipient.
        if self.private_texts.find(chat, sender, id).is_none()
            && self.private_media.find(chat, sender, id).is_none()
        {
            return Err(Error::Invalid("Unknown private WhatsApp message"));
        }
        let chat = user_address(chat).ok_or(Error::Invalid("Invalid private WhatsApp chat"))?;
        self.react_to_message(chat, sender, id, emoji, false)
    }

    fn react_to_message(
        &self,
        chat: Jid,
        sender: &str,
        id: &str,
        emoji: String,
        from_me: bool,
    ) -> Result<PendingText, Error> {
        let target = ReactionTarget {
            chat,
            sender: user_address(sender).ok_or(Error::Invalid("Invalid WhatsApp participant"))?,
            from_me,
        };
        let action = Interaction::reaction(id, emoji, Some(target))?;
        let (request, pending) = Request::prepare(Outgoing::Interaction(action));
        self.enqueue(request, pending)
    }

    pub(super) fn buttons(
        &self,
        recipient: &str,
        body: String,
        buttons: Vec<(String, ButtonAction)>,
    ) -> Result<PendingText, Error> {
        let to = address(recipient, false).ok_or(Error::Invalid("Invalid WhatsApp recipient"))?;
        let buttons = Buttons::new(body, buttons)?;
        let (request, pending) = Request::prepare(Outgoing::Message(to, Body::Buttons(buttons)));
        self.enqueue(request, pending)
    }

    fn enqueue(&self, request: Request, pending: PendingText) -> Result<PendingText, Error> {
        self.requests
            .try_send(request)
            .map_err(|_| Error::Unavailable("WhatsApp outbox unavailable"))?;
        Ok(pending)
    }

    fn interact(&self, action: Interaction) -> Result<PendingText, Error> {
        if !self.self_chat {
            return Err(Error::Unavailable("WhatsApp self-chat is disabled"));
        }
        let (request, pending) = Request::prepare(Outgoing::Interaction(action));
        self.enqueue(request, pending)
    }

    pub(super) fn self_poll(
        &self,
        question: String,
        choices: Vec<String>,
    ) -> Result<PendingText, Error> {
        self.interact(Interaction::poll(question, choices)?)
    }

    pub(super) fn react(&self, id: &str, emoji: String) -> Result<PendingText, Error> {
        self.interact(Interaction::reaction(id, emoji, None)?)
    }

    pub(super) fn send_typing(&self, recipient: &str, active: bool) -> Result<PendingText, Error> {
        let to =
            address(recipient, self.groups).ok_or(Error::Invalid("Invalid WhatsApp recipient"))?;
        self.activity(
            to,
            if active {
                Activity::Typing
            } else {
                Activity::Paused
            },
        )
    }

    pub(super) fn send_recording(
        &self,
        recipient: &str,
        active: bool,
    ) -> Result<PendingText, Error> {
        let to = address(recipient, false).ok_or(Error::Invalid("Invalid private recipient"))?;
        self.activity(
            to,
            if active {
                Activity::Recording
            } else {
                Activity::Paused
            },
        )
    }

    fn activity(&self, to: Jid, activity: Activity) -> Result<PendingText, Error> {
        let (result, rx) = oneshot::channel();
        let route = Arc::new(OnceLock::new());
        self.typing
            .try_send(Typing {
                to,
                activity,
                route: Arc::clone(&route),
                result,
            })
            .map_err(|_| Error::Unavailable("WhatsApp typing unavailable"))?;
        Ok(PendingText {
            result: Mutex::new(rx),
            typing_route: Some(route),
        })
    }
}

impl Service {
    pub(super) fn register(&self, client: &Arc<Client>) {
        drop(self.inbox.client.set(Arc::downgrade(client)));
    }

    pub(super) async fn run(&self, client: &Arc<Client>, account: &str, stop: &CancellationToken) {
        // A typing update must never wait for an unrelated message's ACK.
        let send_states = async {
            while let Some(Ok(state)) = stop.run_until_cancelled(self.typing.recv()).await {
                state.dispatch(client, account).await;
            }
        };
        let send_messages = async {
            while let Some(Ok(request)) = stop.run_until_cancelled(self.requests.recv()).await {
                request
                    .dispatch(client, account, stop, Some(&self.inbox))
                    .await;
            }
        };
        // The same linked device can take an approved call or contact lookup
        // without a second login. Those operations keep their own stop token.
        let serve_lines = async {
            while let Some(Ok((mut line, _permit))) =
                stop.run_until_cancelled(self.lines.recv()).await
            {
                let cancel = line.stop.clone();
                let result = {
                    let task =
                        line.use_line(Arc::clone(client), account, &cancel, Some(&self.inbox));
                    tokio::pin!(task);
                    tokio::select! {
                        result = &mut task => result,
                        () = stop.cancelled() => {
                            cancel.cancel();
                            task.await
                        }
                    }
                };
                super::finish(&line.status, result);
            }
        };
        let download = async {
            while let Ok(request) = self.downloads.recv().await {
                request.run(client, account).await;
            }
        };
        tokio::join!(
            send_messages,
            Box::pin(send_states),
            serve_lines,
            Box::pin(stop.run_until_cancelled(download))
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Session;
    use whatsapp_rust::{
        NodeBuilder,
        prelude::{BatchOrigin, MessageBatch, MessageInfo},
        test_support::CallFixture,
        wacore::types::message::MessageSource,
        waproto::whatsapp::ContextInfo,
    };

    type Result = std::result::Result<(), Box<dyn std::error::Error + Send + Sync>>;

    pub(super) fn received(info: MessageInfo, message: Message) -> InboundMessage {
        InboundMessage::builder()
            .info(Arc::new(info))
            .message(Arc::new(message))
            .build()
    }

    pub(super) fn direct() -> MessageInfo {
        MessageInfo {
            source: MessageSource {
                sender: Jid::lid_device("111111111111111", 2),
                chat: Jid::lid("111111111111111"),
                ..Default::default()
            },
            id: "WA1".into(),
            push_name: "Chloé".into(),
            ..Default::default()
        }
    }

    #[test]
    fn direct_and_group_addresses_are_distinct() {
        for pn in ["+12025550123", "12025550123", "12025550123@s.whatsapp.net"] {
            assert_eq!(address(pn, false), Some(Jid::pn("12025550123")));
        }
        assert_eq!(
            address("12025550123@lid", false),
            Some(Jid::lid("12025550123"))
        );
        for group in ["1234", "123-456"] {
            let jid = format!("{group}@g.us");
            assert_eq!(address(&jid, true), Some(Jid::group(group)));
            assert!(address(&jid, false).is_none());
        }
        for invalid in [
            "",
            "0",
            "+01",
            "1:2@lid",
            "12:3@s.whatsapp.net",
            "12@newsletter",
            "status@broadcast",
            "12@g.us@lid",
            "12-@g.us",
            "1-2-3@g.us",
            "+123@lid",
            "123 @lid",
        ] {
            assert!(address(invalid, true).is_none(), "{invalid}");
        }
    }

    #[test]
    fn sdk_batch_preserves_order_sender_and_group_without_own_echo() {
        let (endpoint, service) = open(TextOptions {
            groups: true,
            ..TextOptions::default()
        });
        let mut group = direct();
        group.id = "WA2".into();
        group.is_offline = true;
        group.source.chat = Jid::group("123-456");
        group.source.sender_alt = Some(Jid::pn("12025550123"));
        group.source.is_group = true;
        let group = received(
            group,
            Message::text_with_context("réponse", ContextInfo::default()),
        );
        assert!(incoming(&group, &open(TextOptions::default()).1.inbox).is_none());
        let mut own = direct();
        own.source.is_from_me = true;
        let batch = MessageBatch::builder()
            .origin(BatchOrigin::OfflineDrain)
            .messages(Arc::from([
                received(direct(), Message::text("  Allô 👋\n")),
                received(own, Message::text("echo")),
                group,
            ]))
            .build();
        service.inbox.handle_event(Arc::new(Event::Messages(batch)));
        let first = endpoint.read().unwrap().unwrap();
        assert_eq!(first.sender_id, "111111111111111@lid");
        assert_eq!(first.raw_jid, first.sender_id);
        assert_eq!(first.chat_jid, first.sender_id);
        assert_eq!(first.body, "  Allô 👋\n");
        assert_eq!(first.push_name, "Chloé");
        assert_eq!(first.message_id, "WA1");
        assert!(!first.is_group);
        assert!(!first.is_offline);
        let second = endpoint.read().unwrap().unwrap();
        assert_eq!(second.message_id, "WA2");
        assert_eq!(second.body, "réponse");
        assert_eq!(second.raw_jid, first.raw_jid);
        assert_eq!(second.sender_id, "+12025550123");
        assert!(second.is_group);
        assert!(second.is_offline);
        assert_eq!(second.chat_jid, "123-456@g.us");
        assert!(endpoint.read().unwrap().is_none());
    }

    #[test]
    fn live_only_filters_each_delivery_before_it_can_fill_the_inbox() {
        let (endpoint, service) = open(TextOptions {
            live_only: true,
            ..TextOptions::default()
        });
        let mut offline = direct();
        offline.is_offline = true;
        let pending = Arc::new(Event::Messages(
            MessageBatch::builder()
                .origin(BatchOrigin::Live)
                .messages(Arc::from([received(offline.clone(), Message::text("old"))]))
                .build(),
        ));
        // More than the entire inbox can arrive while the session starts.
        for _ in 0..257 {
            service.inbox.handle_event(Arc::clone(&pending));
        }
        let mixed = MessageBatch::builder()
            .origin(BatchOrigin::OfflineDrain)
            .messages(Arc::from([
                received(offline, Message::text("pending")),
                received(direct(), Message::text("new")),
            ]))
            .build();
        service.inbox.handle_event(Arc::new(Event::Messages(mixed)));
        let text = endpoint.read().unwrap().unwrap();
        assert_eq!(text.body, "new");
        assert!(!text.is_offline);
        assert!(endpoint.read().unwrap().is_none());
    }

    #[tokio::test]
    async fn own_group_messages_require_a_verified_other_device_and_exclude_our_sends() -> Result {
        let fixture = CallFixture::new().await?;
        let (endpoint, service) = open(TextOptions {
            groups: true,
            own_group_messages: true,
            live_only: true,
            ..TextOptions::default()
        });
        let mut phone = direct();
        phone.source.is_from_me = true;
        phone.source.sender = Jid::pn("15550002222");
        phone.source.chat = Jid::group("123-456");
        phone.source.is_group = true;
        let text = |info| received(info, Message::text("Matcha tu es là ?"));
        assert!(incoming(&text(phone.clone()), &service.inbox).is_none());
        service.register(fixture.client());
        for options in [
            TextOptions {
                groups: true,
                ..TextOptions::default()
            },
            TextOptions {
                own_group_messages: true,
                ..TextOptions::default()
            },
        ] {
            let (_, other) = open(options);
            other.register(fixture.client());
            assert!(incoming(&text(phone.clone()), &other.inbox).is_none());
        }
        let mut note = phone.clone();
        note.source.is_group = false;
        note.source.chat = note.source.sender.clone();
        let mut peer = phone.clone();
        peer.source.sender_alt = Some(phone.source.sender.clone());
        peer.source.sender = fixture.peer().clone();
        let mut wrong_domain = phone.clone();
        wrong_domain.source.sender = Jid::lid("15550002222");
        let mut local = phone.clone();
        local.source.sender = fixture.client().lid().unwrap();
        let mut offline = phone.clone();
        offline.is_offline = true;
        let mut echo = phone.clone();
        echo.id = "our-send".into();
        service.inbox.remember_send("our-send");
        let mut mismatched = phone.clone();
        mismatched.source.recipient = Some(fixture.peer().clone());
        let mut linked = phone.clone();
        linked.source.sender = Jid::lid_device("111111111111111", 2);
        linked.id = "WA2".into();
        let batch = MessageBatch::builder()
            .origin(BatchOrigin::Live)
            .messages(Arc::from([
                text(note),
                text(peer),
                text(wrong_domain),
                text(local),
                text(offline),
                text(echo),
                text(mismatched),
                text(phone),
                text(linked),
            ]))
            .build();
        service.inbox.handle_event(Arc::new(Event::Messages(batch)));
        for (id, sender) in [
            ("WA1", "15550002222@s.whatsapp.net"),
            ("WA2", "111111111111111@lid"),
        ] {
            let item = endpoint.read().unwrap().unwrap();
            assert!(item.is_from_me && item.is_group);
            assert_eq!(item.sender_id, "+15550002222");
            assert_eq!(item.message_id, id);
            assert_eq!(item.raw_jid, sender);
            assert_eq!(item.chat_jid, "123-456@g.us");
            assert!(
                endpoint
                    .reply(&item.chat_jid, sender, id, "Oui !".to_owned())
                    .is_ok()
            );
        }
        assert!(endpoint.read().unwrap().is_none());
        fixture.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn self_chat_requires_our_chat_and_a_different_device() -> Result {
        let fixture = CallFixture::new().await?;
        let (endpoint, service) = open(TextOptions {
            self_chat: true,
            groups: true,
            live_only: true,
            ..TextOptions::default()
        });
        let mut phone = direct();
        phone.source.is_from_me = true;
        phone.source.sender = Jid::pn("15550002222");
        phone.source.chat = phone.source.sender.clone();
        let note = |info| received(info, Message::text("note"));
        // No identity yet, then a registered device with self-chat disabled.
        assert!(incoming(&note(phone.clone()), &service.inbox).is_none());
        let (_, defaults) = open(TextOptions::default());
        defaults.register(fixture.client());
        assert!(incoming(&note(phone.clone()), &defaults.inbox).is_none());
        service.register(fixture.client());

        let mut linked = direct();
        linked.source.is_from_me = true;
        linked.source.recipient = Some(linked.source.chat.clone());
        linked.source.recipient_alt = Some(phone.source.chat.clone());
        linked.id = "WA2".into();
        let mut mixed = linked.clone();
        mixed.source.chat = phone.source.chat.clone();
        mixed.source.recipient = Some(mixed.source.chat.clone());
        mixed.id = "WA3".into();
        let mut offline = phone.clone();
        offline.is_offline = true;
        let mut local = linked.clone();
        local.source.sender = fixture.client().lid().unwrap();
        let mut peer = phone.clone();
        peer.source.chat = fixture.peer().clone();
        peer.source.recipient = Some(peer.source.chat.clone());
        let mut group = phone.clone();
        group.source.chat = Jid::group("123-456");
        group.source.is_group = true;
        let mut wrong_domain = phone.clone();
        wrong_domain.source.chat = Jid::lid("15550002222");
        let mut other = phone.clone();
        other.source.sender = fixture.peer().clone();
        let mut misdirected = linked.clone();
        misdirected.source.recipient_alt = Some(Jid::pn("12025550123"));
        let batch = MessageBatch::builder()
            .origin(BatchOrigin::Live)
            .messages(Arc::from([
                note(offline),
                note(local),
                note(peer),
                note(group),
                note(wrong_domain),
                note(other),
                note(misdirected),
                note(phone),
                note(linked),
                note(mixed),
                note(direct()),
            ]))
            .build();
        service.inbox.handle_event(Arc::new(Event::Messages(batch)));
        for (id, chat) in [
            ("WA1", "15550002222@s.whatsapp.net"),
            ("WA2", "111111111111111@lid"),
            ("WA3", "15550002222@s.whatsapp.net"),
        ] {
            let text = endpoint.read().unwrap().unwrap();
            assert!(text.is_from_me);
            assert_eq!(text.sender_id, "+15550002222");
            assert_eq!(text.message_id, id);
            assert_eq!(text.chat_jid, chat);
        }
        assert!(!endpoint.read().unwrap().unwrap().is_from_me);
        assert!(endpoint.read().unwrap().is_none());
        fixture.shutdown().await?;
        Ok(())
    }

    #[test]
    fn ignores_non_text_edits_status_and_unroutable_messages() {
        let (_, service) = open(TextOptions::default());
        let mut info = direct();
        info.source.sender = Jid::pn_device("12025550123", 3);
        info.source.chat = Jid::pn("12025550123");
        let text = |info| incoming(&received(info, Message::text("hey")), &service.inbox);
        assert_eq!(text(info.clone()).unwrap().sender_id, "+12025550123");
        for message in [Message::default(), Message::text("  ")] {
            assert!(incoming(&received(info.clone(), message), &service.inbox).is_none());
        }
        for chat in [
            Jid::pn("12025550124"),
            Jid::newsletter("123"),
            Jid::status_broadcast(),
        ] {
            let mut bad = info.clone();
            bad.source.chat = chat;
            assert!(text(bad).is_none());
        }
        info.is_status_stanza = true;
        assert!(text(info.clone()).is_none());
        info.is_status_stanza = false;
        info.edit = EditAttribute::MessageEdit;
        assert!(text(info).is_none());
    }

    #[tokio::test]
    async fn group_typing_and_pause_use_only_the_group_address() -> Result {
        let fixture = CallFixture::new().await?;
        let (endpoint, service) = open(TextOptions {
            groups: true,
            ..TextOptions::default()
        });
        let client = fixture.client();
        service.register(client);
        let stop = CancellationToken::new();
        let exercise = async {
            for active in [true, false] {
                let pending = endpoint.send_typing("123-456@g.us", active).unwrap();
                loop {
                    if let Some(result) = pending.poll() {
                        assert_eq!(result, ("sent", None));
                        break;
                    }
                    tokio::task::yield_now().await;
                }
                assert_eq!(pending.typing_route(), Some("group"));
            }
            stop.cancel();
        };
        timeout(Duration::from_secs(3), async {
            tokio::join!(service.run(client, "15550002222", &stop), exercise);
        })
        .await?;
        let frames = fixture.outgoing_stanzas()?;
        let states: Vec<_> = frames.iter().filter(|n| n.tag == "chatstate").collect();
        assert_eq!(states.len(), 2);
        for (node, state) in states.iter().zip(["composing", "paused"]) {
            assert_eq!(node.as_node_ref().attrs().jid("to"), Jid::group("123-456"));
            assert!(node.as_node_ref().get_optional_child(state).is_some());
        }
        fixture.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn private_voice_notes_and_recording_stay_on_the_private_route() -> Result {
        let fixture = CallFixture::new().await?;
        let client = fixture.client();
        let (endpoint, service) = open(TextOptions {
            groups: true,
            ..Default::default()
        });
        service.register(client);
        assert!(endpoint.send_recording("123@g.us", true).is_err());
        assert!(endpoint.voice_note("123@g.us", &[0, 0], 24000).is_err());
        assert!(endpoint.voice_note("123@lid", &[], 24000).is_err());
        let cancelled = endpoint.voice_note("123@lid", &[0, 0], 24000).unwrap();
        cancelled.cancel();
        assert!(service.requests.try_recv().unwrap().result.is_closed());
        for active in [true, false] {
            let pending = endpoint.send_recording("123@lid", active).unwrap();
            service
                .typing
                .try_recv()
                .unwrap()
                .dispatch(client, "15550002222")
                .await;
            assert_eq!(pending.poll(), Some(("sent", None)));
            let wire = fixture.outgoing_stanzas()?;
            let sent = wire
                .iter()
                .rfind(|n| n.tag == "chatstate")
                .unwrap()
                .as_node_ref();
            assert_eq!(sent.attrs().jid("to"), Jid::lid("123"));
            if active {
                let state = sent.get_optional_child("composing").unwrap();
                assert_eq!(
                    state.attrs().optional_string("media").as_deref(),
                    Some("audio")
                );
            } else {
                assert!(sent.get_optional_child("paused").is_some());
            }
        }
        fixture.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn typing_keeps_phone_numbers_until_the_account_migrates() -> Result {
        let fixture = CallFixture::new().await?;
        let client = fixture.client();
        let peer_phone = fixture.cache_peer_phone("12025550123").await;
        assert!(!client.is_lid_migrated().await);
        let (endpoint, service) = open(TextOptions::default());
        service.register(client);
        assert!(endpoint.send_typing("123@g.us", true).is_err());
        // The fixture has already sent its own presence during login.
        let start = fixture.outgoing_stanzas()?.len();
        let stop = CancellationToken::new();
        let exercise = async {
            let phone = client.pn().unwrap().to_non_ad();
            let lid = client.lid().unwrap().to_non_ad();
            let own_lid = lid.to_string();
            for (target, active, chat) in [
                ("+15550002222", true, phone.clone()),
                ("15550002222@s.whatsapp.net", false, phone),
                (own_lid.as_str(), true, lid),
                ("+12025550123", true, peer_phone),
                ("12025550123@lid", false, Jid::lid("12025550123")),
            ] {
                let tag = if active { "composing" } else { "paused" };
                let pending = endpoint.send_typing(target, active).unwrap();
                let outcome = loop {
                    if let Some(outcome) = pending.poll() {
                        break outcome;
                    }
                    tokio::task::yield_now().await;
                };
                assert_eq!(outcome, ("sent", None));
                assert_eq!(
                    pending.typing_route(),
                    Some(if chat.is_lid() { "lid" } else { "pn" })
                );
                let wire = fixture.outgoing_stanzas().unwrap();
                let sent = wire.iter().rfind(|n| n.tag == "chatstate").unwrap();
                let node = sent.as_node_ref();
                assert_eq!(node.attrs().jid("to"), chat);
                assert!(node.get_attr("from").is_none());
                assert!(node.get_optional_child(tag).is_some());
            }
            stop.cancel();
        };
        timeout(Duration::from_secs(3), async {
            tokio::join!(service.run(client, "15550002222", &stop), exercise);
        })
        .await?;
        let wire = fixture.outgoing_stanzas()?;
        let updates = &wire[start..];
        assert_eq!(updates.iter().filter(|n| n.tag == "chatstate").count(), 5);
        assert!(
            !updates
                .iter()
                .any(|n| n.tag == "message" || n.tag == "presence")
        );
        fixture.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn typing_follows_the_direct_message_address_on_migrated_accounts() -> Result {
        check_typing_sequence(false).await
    }

    #[tokio::test]
    async fn typing_and_both_markers_target_the_same_linked_account() -> Result {
        check_typing_sequence(true).await
    }

    async fn check_typing_sequence(self_chat: bool) -> Result {
        use whatsapp_rust::store::commands::DeviceCommand;

        let fixture = CallFixture::new().await?;
        let client = fixture.client();
        let number = if self_chat {
            // Model our companion (1) sending to the fixture's other two
            // devices (primary 0 and companion 2) on the same account.
            client
                .persistence_manager()
                .process_command(DeviceCommand::SetLid(Some(
                    fixture.peer().clone().with_device(1),
                )))
                .await;
            "15550002222"
        } else {
            "12025550123"
        };
        client
            .persistence_manager()
            .process_command(DeviceCommand::SetLidMigrated(true))
            .await;
        let own = client.pn().unwrap().to_non_ad();
        let own_lid = client.lid().unwrap().to_non_ad();
        assert_eq!(typing_target(client, "15550002222", own).await, own_lid);
        for to in [Jid::pn("12025550124"), Jid::group("123"), own_lid] {
            assert_eq!(typing_target(client, "15550002222", to.clone()).await, to);
        }
        let phone = fixture.cache_peer_phone(number).await;
        let target = format!("+{number}");
        let (endpoint, service) = open(TextOptions {
            self_chat,
            ..TextOptions::default()
        });
        service.register(client);
        let stop = CancellationToken::new();
        let exercise = async {
            client
                .send(SendRequest::new(&phone, Message::text("START")))
                .await
                .unwrap();
            for active in [true, true, true, false] {
                let pending = endpoint.send_typing(&target, active).unwrap();
                let outcome = loop {
                    if let Some(outcome) = pending.poll() {
                        break outcome;
                    }
                    tokio::task::yield_now().await;
                };
                assert_eq!(outcome, ("sent", None));
                assert_eq!(pending.typing_route(), Some("lid"));
            }
            client
                .send(SendRequest::new(&phone, Message::text("END")))
                .await
                .unwrap();
            stop.cancel();
        };
        timeout(Duration::from_secs(5), async {
            tokio::join!(service.run(client, "15550002222", &stop), exercise);
        })
        .await?;
        let wire = fixture.outgoing_stanzas()?;
        let sent: Vec<_> = wire
            .iter()
            .filter(|n| n.tag == "message" || n.tag == "chatstate")
            .collect();
        assert_eq!(sent.len(), 6);
        for (i, stanza) in sent.iter().enumerate() {
            let node = stanza.as_node_ref();
            assert_eq!(node.attrs().jid("to"), *fixture.peer(), "{}", stanza.tag);
            if i == 0 || i == 5 {
                assert_eq!(stanza.tag, "message");
            } else {
                assert_eq!(stanza.tag, "chatstate");
                assert!(
                    node.get_optional_child(if i == 4 { "paused" } else { "composing" })
                        .is_some()
                );
            }
        }
        fixture.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn send_waits_for_its_message_ack_and_propagates_rejection() -> Result {
        let fixture = CallFixture::new().await?;
        let client = fixture.client();
        let (_, service) = open(TextOptions {
            self_chat: true,
            ..TextOptions::default()
        });
        service.register(client);
        let reply = ("Québec".to_owned(), ButtonAction::Reply("local".into()));
        let link = (
            "Map".to_owned(),
            ButtonAction::Url("https://example.org/map".into()),
        );
        for (expected, options) in [
            ("acknowledged", vec![]),
            ("rejected", vec![]),
            ("acknowledged", vec![reply.clone()]),
            ("acknowledged", vec![link.clone()]),
            ("acknowledged", vec![reply.clone(), link.clone()]),
            ("rejected", vec![reply, link]),
        ] {
            let card = !options.is_empty();
            let has_reply = options
                .iter()
                .any(|(_, action)| matches!(action, ButtonAction::Reply(_)));
            let content = if card {
                Body::Buttons(Buttons::new("Where?".into(), options).unwrap())
            } else {
                Body::Text("synthetic text".to_owned())
            };
            let observe = client.wait_for_sent_node(NodeFilter::tag("message"));
            let operation = send(
                client,
                "15550002222",
                fixture.peer(),
                content,
                Duration::from_secs(5),
                Some(&service.inbox),
            );
            tokio::pin!(operation);
            let stanza = tokio::select! {
                result = &mut operation => panic!("finished before ack: {result:?}"),
                sent = timeout(Duration::from_secs(3), observe) => sent??,
            };
            let node = stanza.as_node_ref();
            assert_eq!(node.attrs().jid("to"), *fixture.peer());
            assert!(node.get_optional_child("participants").is_some());
            if card {
                let flow = node
                    .get_optional_child("biz")
                    .unwrap()
                    .get_optional_child("interactive")
                    .unwrap()
                    .get_optional_child("native_flow")
                    .unwrap();
                assert_eq!(
                    flow.attrs().optional_string("name").as_deref(),
                    Some("mixed")
                );
                assert!(node.get_optional_child("bot").is_none());
            }
            let id = node.attrs().optional_string("id").unwrap().into_owned();
            // Even a copy with a bare sender JID arriving before the ACK
            // cannot turn this session's output into another agent turn.
            let mut echo = direct();
            echo.source.is_from_me = true;
            echo.source.sender = echo.source.chat.clone();
            echo.id = id.as_str().into();
            assert!(incoming(&received(echo, Message::text("echo")), &service.inbox).is_none());
            let ack =
                |class: &str, id: &str| NodeBuilder::new("ack").attr("class", class).attr("id", id);
            fixture.inject(ack("call", &id).build()).await?;
            fixture.inject(ack("message", "other").build()).await?;
            assert!(
                timeout(Duration::from_millis(20), &mut operation)
                    .await
                    .is_err()
            );
            let mut response = ack("message", &id);
            if expected == "rejected" {
                response = response.attr("error", "403");
            }
            fixture.inject(response.build()).await?;
            assert_eq!(
                timeout(Duration::from_secs(2), operation).await?,
                (expected, Some(id.clone()))
            );
            if card {
                let reply = buttons::test_reply(&format!("rk:{id}:0"), &id);
                let tap = service
                    .inbox
                    .cards
                    .select(&reply, fixture.peer(), fixture.peer());
                assert_eq!(tap.is_some(), has_reply && expected == "acknowledged");
            }
        }
        fixture.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn missing_ack_is_unconfirmed_without_resend() -> Result {
        let fixture = CallFixture::new().await?;
        let (status, id) = send(
            fixture.client(),
            "15550002222",
            fixture.peer(),
            Body::Text("hello".into()),
            Duration::from_millis(500),
            None,
        )
        .await;
        assert_eq!(status, "unconfirmed");
        let sent = fixture.outgoing_stanzas()?;
        let texts: Vec<_> = sent.iter().filter(|node| node.tag == "message").collect();
        assert_eq!(texts.len(), 1);
        assert_eq!(
            texts[0]
                .as_node_ref()
                .attrs()
                .optional_string("id")
                .as_deref(),
            id.as_deref()
        );
        fixture.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn outbound_only_uses_one_command_without_subscription() -> Result {
        let fixture = CallFixture::new().await?;
        fixture.cache_peer_phone("12025550123").await;
        let stop = CancellationToken::new();
        let (session, mut worker) = Session::channels(true, stop.clone());
        assert!(worker.text.is_none() && session.text.is_none());
        let drive = worker.serve(Arc::clone(fixture.client()), Some("15550002222"), &stop);
        let exercise = async {
            while session.state() != "ready" {
                tokio::task::yield_now().await;
            }
            let observe = fixture
                .client()
                .wait_for_sent_node(NodeFilter::tag("message"));
            assert!(session.send_text_once("1111@lid", "no".into()).is_err());
            let pending = session
                .send_text_once("+12025550123", "once".into())
                .unwrap();
            assert!(
                session
                    .send_text_once("+12025550123", "again".into())
                    .is_err()
            );
            let sent = observe.await.unwrap();
            let id = sent
                .as_node_ref()
                .attrs()
                .optional_string("id")
                .unwrap()
                .into_owned();
            assert!(pending.poll().is_none());
            fixture
                .inject(
                    NodeBuilder::new("ack")
                        .attr("id", &id)
                        .attr("class", "message")
                        .build(),
                )
                .await
                .unwrap();
            (pending, id)
        };
        let (done, (pending, id)) = timeout(Duration::from_secs(4), async {
            tokio::join!(drive, exercise)
        })
        .await?;
        done.unwrap();
        assert_eq!(pending.poll(), Some(("acknowledged", Some(id))));
        fixture.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn incoming_offer_uses_the_shared_line_and_releases_it_on_setup_failure() -> Result {
        let fixture = CallFixture::new().await?;
        let stop = CancellationToken::new();
        let (mut session, mut worker) = Session::channels(false, stop.clone());
        let (endpoint, service) = open(TextOptions::default());
        service.register(fixture.client());
        let _subscription = fixture
            .client()
            .subscribe_handler(Arc::<Inbox>::clone(&service.inbox));
        session.text = Some(endpoint);
        worker.text = Some(service);
        let drive = worker.serve(Arc::clone(fixture.client()), Some("15550002222"), &stop);
        let exercise = async {
            while session.state() != "ready" {
                tokio::task::yield_now().await;
            }
            assert_eq!(session.read_call().unwrap(), None);
            // Use production signaling ingress but omit the encrypted media block.
            // Even a recognized caller must not open a network media connection here.
            fixture
                .inject(
                    NodeBuilder::new("call")
                        .attr("from", fixture.peer().clone())
                        .attr("id", "OFFER")
                        .attr("t", "1766847151")
                        .children([NodeBuilder::new("offer")
                            .attr("call-creator", fixture.peer().clone())
                            .attr("caller_pn", Jid::pn("12025550123"))
                            .attr("call-id", "INBOUND")
                            // Also present on direct audio offers in the SDK's
                            // offer_audio_only example, without a group snapshot.
                            .attr("joinable", "1")
                            .children([NodeBuilder::new("audio")
                                .attr("enc", "opus")
                                .attr("rate", "16000")
                                .build()])
                            .build()])
                        .build(),
                )
                .await
                .unwrap();
            let (ticket, caller) = session.read_call().unwrap().unwrap();
            assert_eq!(session.read_call_event().unwrap(), Some("listening"));
            assert_eq!(session.read_call_event().unwrap(), Some("direct_joinable"));
            assert_eq!(caller, fixture.peer().to_non_ad().to_string());
            assert!(!session.line_busy());
            let line = session.answer_call(ticket).unwrap();
            assert!(session.line_busy());
            assert!(session.answer_call(ticket).is_err());
            assert!(session.open_line().is_err());
            while !line.finished() {
                tokio::task::yield_now().await;
            }
            assert_eq!(line.failure(), Some("media_setup"));
            assert_eq!(session.state(), "ready");
            assert!(!session.line_busy());
            session.close();
        };
        timeout(
            Duration::from_secs(4),
            Box::pin(async {
                let (result, ()) = tokio::join!(drive, exercise);
                result.unwrap();
            }),
        )
        .await?;
        fixture.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn shared_call_can_end_without_closing_the_text_session() -> Result {
        let fixture = CallFixture::new().await?;
        fixture.cache_peer_phone("12025550123").await;
        let stop = CancellationToken::new();
        let (mut session, mut worker) = Session::channels(false, stop.clone());
        let (endpoint, service) = open(TextOptions::default());
        let inbox = Arc::clone(&service.inbox);
        service.register(fixture.client());
        session.text = Some(endpoint);
        worker.text = Some(service);
        let drive = worker.serve(Arc::clone(fixture.client()), Some("15550002222"), &stop);
        let exercise = async {
            while session.state() != "ready" {
                tokio::task::yield_now().await;
            }
            assert!(!session.line_busy());
            let line = session.open_line().unwrap();
            assert!(session.line_busy());
            while line.state() == "connecting" {
                tokio::task::yield_now().await;
            }
            line.dial("+12025550123").unwrap();
            fixture.next_offer().await.unwrap().complete().unwrap();
            while line.state() == "ready" {
                tokio::task::yield_now().await;
            }
            assert_eq!(line.state(), "dialing");
            assert!(session.open_line().is_err());
            let batch = MessageBatch::builder()
                .origin(BatchOrigin::Live)
                .messages(Arc::from([received(
                    direct(),
                    Message::text("while dialing"),
                )]))
                .build();
            inbox.handle_event(Arc::new(Event::Messages(batch)));
            assert_eq!(session.read_text().unwrap().unwrap().body, "while dialing");
            line.close();
            while !line.finished() {
                tokio::task::yield_now().await;
            }
            assert_eq!(line.hangup_status(), Some("sent"));
            assert_eq!(session.state(), "ready");
            let observe = fixture
                .client()
                .wait_for_sent_node(NodeFilter::tag("message"));
            let pending = session
                .send_text("+12025550123", "still here".into())
                .unwrap();
            let cancelled = session.send_text("+12025550123", "queued".into()).unwrap();
            cancelled.cancel();
            let sent = observe.await.unwrap();
            let id = sent
                .as_node_ref()
                .attrs()
                .optional_string("id")
                .unwrap()
                .into_owned();
            assert!(pending.poll().is_none());
            fixture
                .inject(
                    NodeBuilder::new("ack")
                        .attr("id", &id)
                        .attr("class", "message")
                        .build(),
                )
                .await
                .unwrap();
            let result = loop {
                if let Some(result) = pending.poll() {
                    break result;
                }
                tokio::task::yield_now().await;
            };
            assert_eq!(result, ("acknowledged", Some(id)));
            pending.cancel();
            let next_line = session.open_line().unwrap();
            next_line.close();
            while !next_line.finished() {
                tokio::task::yield_now().await;
            }
            session.close();
        };
        timeout(
            Duration::from_secs(5),
            Box::pin(async {
                let (done, ()) = tokio::join!(drive, exercise);
                done.unwrap();
            }),
        )
        .await?;
        let sent = fixture.outgoing_stanzas()?;
        assert_eq!(
            sent.iter().filter(|stanza| stanza.tag == "message").count(),
            1
        );
        fixture.shutdown().await?;
        Ok(())
    }
}

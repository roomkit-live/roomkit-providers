//! Accept only routable deliveries, suppress local echoes and retain reply targets on read.
use std::{sync::Arc, time::Duration};
use whatsapp_rust::{
    async_channel,
    prelude::{Event, EventHandler, EventInterest, EventKind, InboundMessage, Jid, Server},
    wacore::{
        time::now_secs,
        types::message::{EditAttribute, MessageInfo},
    },
};

use super::{Endpoint, GroupContext, Inbox, media};
use crate::{
    Error,
    address::{self, sender_id},
};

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
    /// Tell senders that this device received their messages, even while the
    /// account's phone is offline. `WhatsApp` shows a second check mark.
    pub delivery_receipts: bool,
    /// Treat private messages from other people as live when they waited
    /// offline for no longer than this. Zero disables it. Groups are excluded.
    pub offline_grace: Duration,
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
    /// Whether `WhatsApp` delivered the message from its offline queue, beyond
    /// [`TextOptions::offline_grace`].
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
    pub(super) media: Option<Arc<media::Media>>,
}

impl std::fmt::Debug for IncomingText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IncomingText")
            .field("is_group", &self.is_group)
            .finish_non_exhaustive()
    }
}

struct Route {
    chat: Jid,
    sender: Jid,
    sender_id: String,
}

// Validate the envelope before touching stateful button, poll or media handlers.
fn verified_route(item: &InboundMessage, inbox: &Inbox) -> Option<Route> {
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
        || address::recipient(&chat.to_string(), inbox.options.groups).as_ref() != Some(&chat)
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
    Some(Route {
        chat,
        sender,
        sender_id,
    })
}

pub(super) fn incoming(item: &InboundMessage, inbox: &Inbox) -> Option<IncomingText> {
    let Route {
        chat,
        sender,
        sender_id,
    } = verified_route(item, inbox)?;
    let info = &item.info;
    let src = &info.source;
    let is_group = src.is_group;
    let is_offline = inbox.is_offline(info);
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
        if is_group || is_offline {
            return None;
        }
        let identity = address::recipient(&sender_id, false)?;
        let (label, reply) = inbox.cards.select(msg, &identity, &chat)?;
        button_reply = Some(reply);
        (None, label)
    } else if let Some(vote) = msg.poll_update_message.as_option() {
        if is_group || !src.is_from_me || is_offline {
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
        if !enabled || is_offline || envelope.ephemeral_message.is_set() {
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
        is_offline,
        message_id: info.id.to_string(),
        timestamp: info.timestamp.as_secs(),
        push_name: info.push_name.to_string(),
        poll_id,
        button_reply,
        media,
        body,
    })
}

impl Inbox {
    fn is_offline(&self, info: &MessageInfo) -> bool {
        let grace = self.options.offline_grace;
        if !info.is_offline || grace.is_zero() || info.source.is_group || info.source.is_from_me {
            return info.is_offline;
        }
        // A time far in the future is as suspect as an old one.
        now_secs().abs_diff(info.timestamp.as_secs()) > grace.as_secs()
    }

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

    pub(super) fn remember_send(&self, id: &str) {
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
            if self.options.live_only && self.is_offline(&item.info) {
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

impl Endpoint {
    pub(crate) fn read(&self) -> Result<Option<IncomingText>, Error> {
        match self.incoming.try_recv() {
            Ok(text) => {
                self.received.remember(&text);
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
}

#[cfg(test)]
mod tests;

//! Match native mentions and same-chat quotes, without trusting embedded quote text.

use std::{
    collections::{HashSet, VecDeque},
    fmt,
    sync::Mutex,
};
use whatsapp_rust::{
    MessageId,
    prelude::{Jid, MessageBuilderExt},
    proto_helpers::build_quote_context,
    waproto::whatsapp::Message,
};

use super::{Inbox, IncomingText};
use crate::address::user_address;

const WINDOW: usize = 256;

/// Addressing hints carried by a group text. Never use these as authorization.
#[derive(Default)]
pub struct GroupContext {
    /// Distinct participant JIDs in the outer message's native mention list.
    pub mentioned_jids: Vec<String>,
    /// A native mention matches this account's phone JID or LID.
    pub mentions_self: bool,
    /// ID of the quoted message in this group.
    pub quoted_message_id: Option<String>,
    /// Participant identified as the author of the quoted message.
    pub quoted_sender_jid: Option<String>,
    /// The quote refers to a recent, acknowledged send by this session in this group.
    pub is_reply_to_assistant: bool,
}

impl fmt::Debug for GroupContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GroupContext").finish_non_exhaustive()
    }
}

impl Inbox {
    pub(super) fn group_context(&self, msg: &Message, chat: &Jid) -> GroupContext {
        let mut result = GroupContext::default();
        // A conversation takes precedence over an extended text in incoming().
        if msg
            .conversation
            .as_deref()
            .is_some_and(|text| !text.is_empty())
        {
            return result;
        }
        let Some(context) = msg
            .extended_text_message
            .as_option()
            .and_then(|text| text.context_info.as_option())
            .or_else(|| msg.image_message.as_option()?.context_info.as_option())
            .or_else(|| msg.audio_message.as_option()?.context_info.as_option())
        else {
            return result;
        };
        let client = self.client.get().and_then(std::sync::Weak::upgrade);
        let pn = client
            .as_ref()
            .and_then(|c| c.pn())
            .map(|id| id.to_non_ad());
        let lid = client
            .as_ref()
            .and_then(|c| c.lid())
            .map(|id| id.to_non_ad());
        let own = |id: &Jid| pn.as_ref() == Some(id) || lid.as_ref() == Some(id);
        let mut seen = HashSet::new();
        for raw in &context.mentioned_jid {
            if let Some(jid) = user_address(raw)
                && seen.insert(raw)
            {
                result.mentions_self |= own(&jid);
                result.mentioned_jids.push(jid.to_string());
            }
        }
        // Same-chat quotes normally omit remote_jid. An explicit different
        // chat must never point into this group's conversation.
        if context
            .remote_jid
            .as_ref()
            .is_some_and(|remote| *remote != chat.to_string())
        {
            return result;
        }
        if let Some(id) = context.stanza_id.as_deref()
            && MessageId::new(id).is_ok()
            && let Some(author) = context.participant.as_deref().and_then(user_address)
        {
            result.quoted_message_id = Some(id.to_owned());
            result.quoted_sender_jid = Some(author.to_string());
            result.is_reply_to_assistant = own(&author) && self.group_replies.contains(chat, id);
        }
        result
    }
}

// Only server-acknowledged group sends count. Direct sends, self-chat polls
// and messages from other devices on the same account cannot trigger a reply.
#[derive(Default)]
pub(super) struct GroupReplies(Mutex<VecDeque<(Jid, String)>>);

impl GroupReplies {
    pub(super) fn remember(&self, chat: &Jid, id: &str) {
        let mut rows = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if rows.len() == WINDOW {
            rows.pop_front();
        }
        rows.push_back((chat.clone(), id.to_owned()));
    }

    fn contains(&self, chat: &Jid, id: &str) -> bool {
        self.0
            .lock()
            .is_ok_and(|rows| rows.iter().any(|(group, sent)| group == chat && sent == id))
    }
}

#[derive(Clone)]
pub(super) struct Quote {
    chat: String,
    sender: String,
    pub(super) from_me: bool,
    id: String,
    text: String,
    pub(super) media: Option<std::sync::Arc<super::media::Media>>,
}

impl Quote {
    pub(super) fn reply(self, body: String) -> Message {
        // Reconstruct only the original text. Never propagate a quote chain,
        // a participant list or nested mentions to other devices.
        let context = build_quote_context(self.id, self.sender, &Message::text(self.text));
        Message::text_with_context(body, context)
    }
}

#[derive(Default)]
pub(super) struct Quotes(Mutex<VecDeque<Quote>>);

impl Quotes {
    pub(super) fn remember(&self, text: &IncomingText) {
        // Bound the retained plaintext even for unusually large deliveries.
        if text.body.chars().count() > 4096 || MessageId::new(&text.message_id).is_err() {
            return;
        }
        let mut rows = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if rows.len() == WINDOW {
            rows.pop_front();
        }
        rows.push_back(Quote {
            chat: text.chat_jid.clone(),
            sender: text.raw_jid.clone(),
            from_me: text.is_from_me,
            id: text.message_id.clone(),
            text: if !text.is_group {
                // Keep only routing and optional attachment references for private messages.
                String::new()
            } else if text.body.is_empty() {
                match text.media_kind() {
                    Some("photo") => "📷".to_owned(),
                    _ => "🎤".to_owned(),
                }
            } else {
                text.body.clone()
            },
            media: text.media.clone(),
        });
    }

    pub(super) fn find(&self, chat: &str, sender: &str, id: &str) -> Option<Quote> {
        self.0
            .lock()
            .ok()?
            .iter()
            .rev()
            .find(|q| q.chat == chat && q.sender == sender && q.id == id)
            .cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::{
        TextOptions,
        inbox::incoming,
        open,
        outbox::{Body, Outgoing},
        tests::{direct, received},
    };
    use whatsapp_rust::{test_support::CallFixture, waproto::whatsapp::ContextInfo};

    const GROUP: &str = "123-456@g.us";
    const MEMBER: &str = "222222222222222@lid";
    const OWN_PN: &str = "15550002222@s.whatsapp.net";
    const OWN_LID: &str = "111111111111111@lid";

    fn group_text(msg: Message, inbox: &Inbox) -> IncomingText {
        let mut info = direct();
        info.source.chat = Jid::group("123-456");
        info.source.sender = Jid::lid_device("222222222222222", 2);
        info.source.is_group = true;
        incoming(&received(info, msg), inbox).unwrap()
    }

    #[tokio::test]
    async fn match_native_mentions_and_acknowledged_group_quotes_only() {
        let fixture = CallFixture::new().await.unwrap();
        let (_, service) = open(TextOptions {
            groups: true,
            ..TextOptions::default()
        });
        service.register(fixture.client());
        let inbox = &service.inbox;
        let group = Jid::group("123-456");
        inbox.group_replies.remember(&group, "sent");
        let parse = |ctx| {
            group_text(Message::text_with_context("@15550002222 ?", ctx), inbox).group_context
        };
        for own in [OWN_LID, OWN_PN] {
            let mut ctx = build_quote_context("sent", own, &Message::text("hidden"));
            ctx.mentioned_jid = vec![
                MEMBER.into(),
                own.into(),
                own.into(),
                GROUP.into(),
                "status@broadcast".into(),
            ];
            let context = parse(ctx.clone());
            assert_eq!(context.mentioned_jids, [MEMBER, own]);
            assert!(context.mentions_self && context.is_reply_to_assistant);
            assert_eq!(context.quoted_message_id.as_deref(), Some("sent"));
            assert_eq!(context.quoted_sender_jid.as_deref(), Some(own));
            assert!(!format!("{context:?}").contains(own));

            ctx.remote_jid = Some("999@g.us".into());
            let other = parse(ctx);
            assert!(other.mentions_self);
            assert!(!other.is_reply_to_assistant);
            assert!(other.quoted_message_id.is_none() && other.quoted_sender_jid.is_none());
        }
        inbox
            .group_replies
            .remember(&Jid::group("999"), "elsewhere");
        for (id, author) in [("elsewhere", OWN_PN), ("phone", OWN_LID), ("sent", MEMBER)] {
            let mut ctx = build_quote_context(id, author, &Message::text("not trusted"));
            ctx.mentioned_jid = vec!["15550002222@lid".into(), "15550002222".into()];
            let context = parse(ctx);
            assert!(!context.mentions_self && !context.is_reply_to_assistant);
            assert_eq!(context.quoted_sender_jid.as_deref(), Some(author));
        }
        let mut ctx = ContextInfo::default();
        ctx.mentioned_jid = vec![OWN_PN.into()];
        let mut nested = ContextInfo::default();
        nested.quoted_message = whatsapp_rust::waproto::protobuf::MessageField::some(
            Message::text_with_context("was mentioned", ctx),
        );
        assert!(!parse(nested).mentions_self);
        for n in 0..WINDOW {
            inbox.group_replies.remember(&group, &n.to_string());
        }
        assert!(!inbox.group_replies.contains(&group, "sent"));
        fixture.shutdown().await.unwrap();
    }

    #[test]
    fn private_reactions_require_a_live_incoming_message_from_this_session() {
        use crate::text::interaction::Interaction;
        let (endpoint, service) = open(TextOptions::default());
        let receive = |offline, own| {
            let mut text = incoming(
                &received(direct(), Message::text("private")),
                &service.inbox,
            )
            .unwrap();
            text.is_offline = offline;
            text.is_from_me = own;
            service.inbox.incoming.try_send(text).unwrap();
            endpoint.read().unwrap().unwrap()
        };
        for (offline, own) in [(true, false), (false, true)] {
            let text = receive(offline, own);
            assert!(
                endpoint
                    .react_to_private(&text.chat_jid, &text.raw_jid, "WA1", "👀".into())
                    .is_err()
            );
        }
        let text = receive(false, false);
        let chat = text.chat_jid.as_str();
        let sender = text.raw_jid.as_str();
        let react = |chat, sender, id, emoji: &str| {
            endpoint.react_to_private(chat, sender, id, emoji.to_owned())
        };
        assert!(react(GROUP, sender, "WA1", "👀").is_err());
        assert!(react(MEMBER, sender, "WA1", "👀").is_err());
        assert!(react(chat, MEMBER, "WA1", "👀").is_err());
        assert!(react(chat, sender, "wrong", "👀").is_err());
        assert!(react(chat, sender, "WA1", "two words").is_err());
        assert!(
            endpoint
                .react_to_group(chat, sender, "WA1", "👀".into())
                .is_err()
        );
        for expected in ["👀", ""] {
            let _pending = react(chat, sender, "WA1", expected).unwrap();
            let request = service.requests.try_recv().unwrap();
            let Outgoing::Interaction(Interaction::Reaction {
                target: Some(target),
                id,
                emoji,
            }) = request.content
            else {
                panic!("expected a private reaction")
            };
            assert_eq!(target.chat.to_string(), chat);
            assert_eq!(target.sender.to_string(), sender);
            assert!(!target.from_me);
            assert_eq!(id.as_str(), "WA1");
            assert_eq!(emoji, expected);
        }
    }

    #[test]
    fn group_reactions_require_the_original_chat_participant_and_id() {
        use crate::text::interaction::Interaction;

        for owner in [false, true] {
            let (endpoint, service) = open(TextOptions {
                groups: true,
                own_group_messages: owner,
                ..TextOptions::default()
            });
            let mut text = group_text(Message::text("Hello"), &service.inbox);
            if owner {
                text.raw_jid = OWN_LID.to_owned();
                text.is_from_me = true;
            }
            service.inbox.incoming.try_send(text).unwrap();
            let author = if owner { OWN_LID } else { MEMBER };
            let react = |chat, sender, id, emoji: &str| {
                endpoint.react_to_group(chat, sender, id, emoji.to_owned())
            };
            assert!(react(GROUP, author, "WA1", "👀").is_err());
            endpoint.read().unwrap().unwrap();
            assert!(react("999@g.us", author, "WA1", "👀").is_err());
            assert!(react(GROUP, OWN_PN, "WA1", "👀").is_err());
            assert!(react(GROUP, author, "wrong", "👀").is_err());
            assert!(react(GROUP, author, "WA1", "two words").is_err());
            assert!(endpoint.react("WA1", "👀".into()).is_err());
            for expected in ["👀", "", "👍"] {
                let _pending = react(GROUP, author, "WA1", expected).unwrap();
                let request = service.requests.try_recv().unwrap();
                let Outgoing::Interaction(Interaction::Reaction {
                    target: Some(target),
                    id,
                    emoji,
                }) = request.content
                else {
                    panic!("expected a group reaction")
                };
                assert_eq!(target.chat.to_string(), GROUP);
                assert_eq!(target.sender.to_string(), author);
                assert_eq!(target.from_me, owner);
                assert_eq!(id.as_str(), "WA1");
                assert_eq!(emoji, expected);
            }
        }
    }

    #[test]
    fn quote_uses_the_original_text_and_cannot_be_redirected() {
        let (endpoint, service) = open(TextOptions {
            groups: true,
            ..TextOptions::default()
        });
        let inbox = &service.inbox;
        let mut ctx = build_quote_context("older", OWN_PN, &Message::text("previous"));
        ctx.mentioned_jid.push(OWN_LID.into());
        inbox
            .incoming
            .try_send(group_text(
                Message::text_with_context("Bonjour", ctx),
                inbox,
            ))
            .unwrap();
        let reply = |chat, sender, id| endpoint.reply(chat, sender, id, "Salut".to_owned());
        assert!(reply(GROUP, MEMBER, "WA1").is_err());
        let mut read = endpoint.read().unwrap().unwrap();
        read.body = "replacement".into();
        assert!(reply("999@g.us", MEMBER, "WA1").is_err());
        assert!(reply(GROUP, OWN_PN, "WA1").is_err());
        assert!(reply(GROUP, MEMBER, "unknown").is_err());
        assert!(reply(MEMBER, MEMBER, "WA1").is_err());
        let _pending = reply(GROUP, MEMBER, "WA1").unwrap();
        let request = service.requests.try_recv().unwrap();
        let Outgoing::Message(to, Body::Reply(quote, text)) = request.content else {
            panic!("expected a group reply");
        };
        assert_eq!(to, Jid::group("123-456"));
        let sent = quote.reply(text);
        let extended = sent.extended_text_message.as_option().unwrap();
        assert_eq!(extended.text.as_deref(), Some("Salut"));
        let ctx = extended.context_info.as_option().unwrap();
        assert_eq!(ctx.stanza_id.as_deref(), Some("WA1"));
        assert_eq!(ctx.participant.as_deref(), Some(MEMBER));
        assert!(ctx.remote_jid.is_none() && ctx.mentioned_jid.is_empty());
        let original = ctx.quoted_message.as_option().unwrap();
        assert_eq!(original.conversation.as_deref(), Some("Bonjour"));
        assert!(original.extended_text_message.is_unset());
        for n in 0..WINDOW {
            read.message_id = n.to_string();
            endpoint.quotes.remember(&read);
        }
        assert!(reply(GROUP, MEMBER, "WA1").is_err());
    }
}

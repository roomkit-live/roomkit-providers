//! Native reply and link buttons. Keep callbacks local and bind each tap to one sent card.

use std::{collections::VecDeque, sync::Mutex};

use serde_json::{Value, json};
use whatsapp_rust::{
    prelude::Jid,
    waproto::{
        protobuf::MessageField,
        whatsapp::{
            self as wa,
            message::{interactive_message as im, interactive_response_message as ir},
        },
    },
};

use crate::Error;

/// The action taken when a native card button is tapped.
#[derive(Clone, PartialEq, Eq)]
pub enum ButtonAction {
    /// Return local callback data with the selected label.
    Reply(String),
    /// Open an absolute HTTP(S) URL on the recipient's device.
    Url(String),
}

impl std::fmt::Debug for ButtonAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Reply(_) => "Reply(…)",
            Self::Url(_) => "Url(…)",
        })
    }
}

impl ButtonAction {
    fn valid(&self) -> bool {
        match self {
            Self::Reply(data) => !data.trim().is_empty() && data.len() <= 256,
            Self::Url(value) => {
                value.len() <= 2048
                    && !value
                        .chars()
                        .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
                    && value.split_once("://").is_some_and(|(scheme, tail)| {
                        (scheme.eq_ignore_ascii_case("http")
                            || scheme.eq_ignore_ascii_case("https"))
                            && tail
                                .split(['/', '?', '#'])
                                .next()
                                .is_some_and(|host| !host.is_empty() && !host.contains('@'))
                    })
                    && url::Url::parse(value).is_ok_and(|url| url.has_host())
            }
        }
    }
}

type Options = Vec<(String, ButtonAction)>;
// Keep the indices of links, but never store a URL as a callback.
type Replies = Vec<Option<(String, String)>>;

pub(super) struct Buttons {
    body: String,
    options: Options,
}

impl Buttons {
    pub(super) fn new(body: String, options: Options) -> Result<Self, Error> {
        if body.trim().is_empty()
            || body.chars().count() > 1024
            || !(1..=3).contains(&options.len())
            || options.iter().enumerate().any(|(index, (label, data))| {
                label.trim().is_empty()
                    || label.chars().count() > 20
                    || label.contains(['\r', '\n'])
                    || !data.valid()
                    || options
                        .iter()
                        .take(index)
                        .any(|(l, d)| l.trim() == label.trim() || d == data)
            })
        {
            return Err(Error::Invalid("Invalid WhatsApp card buttons"));
        }
        Ok(Self { body, options })
    }

    pub(super) fn encode(self, id: &str) -> (wa::Message, Replies) {
        let mut flow = im::NativeFlowMessage::default();
        flow.message_version = Some(1);
        flow.message_params_json = Some("{}".into());
        let mut replies = Vec::with_capacity(self.options.len());
        for (index, (label, action)) in self.options.into_iter().enumerate() {
            let mut button = im::native_flow_message::NativeFlowButton::default();
            let (name, params) = match action {
                ButtonAction::Reply(data) => {
                    let params = json!({"display_text": label, "id": format!("rk:{id}:{index}")});
                    replies.push(Some((label, data)));
                    ("quick_reply", params)
                }
                ButtonAction::Url(url) => {
                    replies.push(None);
                    (
                        "cta_url",
                        json!({"display_text": label, "url": url, "merchant_url": url}),
                    )
                }
            };
            button.name = Some(name.into());
            button.button_params_json = Some(params.to_string());
            flow.buttons.push(button);
        }
        let mut body = im::Body::default();
        body.text = Some(self.body);
        let mut card = wa::message::InteractiveMessage::default();
        card.body = MessageField::some(body);
        card.interactive_message = Some(im::InteractiveMessage::NativeFlowMessage(Box::new(flow)));
        let mut message = wa::Message::default();
        message.interactive_message = MessageField::some(card);
        (message, replies)
    }
}

struct Card {
    id: String,
    to: Jid,
    options: Replies,
}

#[derive(Default)]
pub(super) struct Cards(Mutex<VecDeque<Card>>);

impl Cards {
    pub(super) fn remember(&self, id: String, to: Jid, options: Replies) {
        let mut cards = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        cards.retain(|card| card.to != to);
        if options.iter().all(Option::is_none) {
            return;
        }
        if cards.len() >= 64 {
            cards.pop_front();
        }
        cards.push_back(Card { id, to, options });
    }

    /// The inbox already checked the chat, sender and (for self-chat) device.
    /// Never trust the display text or callback data supplied by a client.
    pub(super) fn select(
        &self,
        msg: &wa::Message,
        sender: &Jid,
        chat: &Jid,
    ) -> Option<(String, (String, String))> {
        let (token, context) = if let Some(reply) = msg.interactive_response_message.as_option() {
            let ir::InteractiveResponseMessage::NativeFlowResponseMessage(flow) =
                reply.interactive_response_message.as_ref()?
            else {
                return None;
            };
            if flow.name.as_deref() != Some("quick_reply") {
                return None;
            }
            let json = flow.params_json.as_deref()?;
            if json.len() > 4096 {
                return None;
            }
            let params: Value = serde_json::from_str(json).ok()?;
            (
                params.get("id")?.as_str()?.to_owned(),
                reply.context_info.as_option(),
            )
        } else if let Some(reply) = msg.buttons_response_message.as_option() {
            (
                reply.selected_button_id.clone()?,
                reply.context_info.as_option(),
            )
        } else {
            let reply = msg.template_button_reply_message.as_option()?;
            (reply.selected_id.clone()?, reply.context_info.as_option())
        };
        // Some clients omit the quoted message. The button ID already carries
        // the original stanza ID. If both are present they must agree.
        let (id, index) = token.strip_prefix("rk:")?.split_once(':')?;
        if context
            .and_then(|c| c.stanza_id.as_deref())
            .is_some_and(|quoted| quoted != id)
        {
            return None;
        }
        let index = match index {
            "0" => 0,
            "1" => 1,
            "2" => 2,
            _ => return None,
        };
        let mut cards = self.0.lock().ok()?;
        let pos = cards.iter().position(|c| {
            c.id == id
                && (c.to == *sender || c.to == *chat)
                && c.options.get(index).is_some_and(Option::is_some)
        })?;
        let mut card = cards.remove(pos)?;
        let (label, data) = card.options.swap_remove(index)?;
        Some((label, (card.id, data)))
    }
}

#[cfg(test)]
pub(super) fn test_reply(token: &str, quoted: &str) -> wa::Message {
    let mut flow = ir::NativeFlowResponseMessage::default();
    flow.name = Some("quick_reply".into());
    flow.params_json = Some(json!({"id": token, "display_text": "untrusted"}).to_string());
    let mut context = wa::ContextInfo::default();
    context.stanza_id = Some(quoted.into());
    let mut reply = wa::message::InteractiveResponseMessage::default();
    reply.context_info = MessageField::some(context);
    reply.interactive_response_message = Some(
        ir::InteractiveResponseMessage::NativeFlowResponseMessage(Box::new(flow)),
    );
    let mut message = wa::Message::default();
    message.interactive_response_message = MessageField::some(reply);
    message
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::{
        TextOptions,
        inbox::incoming,
        open,
        tests::{direct, received},
    };
    use whatsapp_rust::test_support::CallFixture;

    fn choices() -> Options {
        vec![
            ("Thé".into(), ButtonAction::Reply("tea".into())),
            (
                "Café ☕".into(),
                ButtonAction::Reply("private.callback".into()),
            ),
        ]
    }

    #[test]
    fn native_flow_preserves_labels_without_disclosing_callback_data() {
        let card = Buttons::new("Quelle boisson ?".into(), choices()).unwrap();
        let (msg, _) = card.encode("card");
        let interactive = msg.interactive_message.as_option().unwrap();
        assert_eq!(
            interactive.body.as_option().unwrap().text.as_deref(),
            Some("Quelle boisson ?")
        );
        let Some(im::InteractiveMessage::NativeFlowMessage(flow)) =
            &interactive.interactive_message
        else {
            panic!("Missing native flow")
        };
        assert_eq!(flow.buttons.len(), 2);
        let button = flow.buttons.last().unwrap();
        assert_eq!(button.name.as_deref(), Some("quick_reply"));
        let params: Value =
            serde_json::from_str(button.button_params_json.as_deref().unwrap()).unwrap();
        assert_eq!(params, json!({"display_text":"Café ☕","id":"rk:card:1"}));
        for invalid in [
            vec![],
            vec![("A".into(), ButtonAction::Reply("id".into())); 4],
            vec![("A".repeat(21), ButtonAction::Reply("id".into()))],
            vec![
                ("A".into(), ButtonAction::Reply("id".into())),
                ("B".into(), ButtonAction::Reply("id".into())),
            ],
        ] {
            assert!(Buttons::new("Q".into(), invalid).is_err());
        }
        let (endpoint, _) = open(TextOptions {
            groups: true,
            ..Default::default()
        });
        assert!(endpoint.buttons("123@g.us", "Q".into(), choices()).is_err());
    }

    #[test]
    fn link_buttons_open_the_exact_url_without_registering_a_callback() {
        let url = "https://example.org/menu?lang=fr&city=Qu%C3%A9bec#soir";
        let link = ("Menu".into(), ButtonAction::Url(url.into()));
        let reply = ("Oui".into(), ButtonAction::Reply("accept".into()));
        let (message, replies) = Buttons::new("Restaurant ?".into(), vec![link.clone(), reply])
            .unwrap()
            .encode("mixed");
        let interactive = message.interactive_message.as_option().unwrap();
        let Some(im::InteractiveMessage::NativeFlowMessage(flow)) =
            &interactive.interactive_message
        else {
            panic!("Missing native flow")
        };
        let button = flow.buttons.first().unwrap();
        assert_eq!(button.name.as_deref(), Some("cta_url"));
        let params: Value =
            serde_json::from_str(button.button_params_json.as_deref().unwrap()).unwrap();
        assert_eq!(
            params,
            json!({"display_text":"Menu", "url":url, "merchant_url":url})
        );
        let cards = Cards::default();
        let to = Jid::pn("12025550123");
        cards.remember("mixed".into(), to.clone(), replies);
        assert!(
            cards
                .select(&test_reply("rk:mixed:0", "mixed"), &to, &to)
                .is_none()
        );
        assert_eq!(
            cards.select(&test_reply("rk:mixed:1", "mixed"), &to, &to),
            Some(("Oui".into(), ("mixed".into(), "accept".into())))
        );
        let (_, links) = Buttons::new("Menu".into(), vec![link])
            .unwrap()
            .encode("links");
        cards.remember("links".into(), to.clone(), links);
        assert!(cards.0.lock().unwrap().is_empty());
        assert!(
            cards
                .select(&test_reply("rk:links:0", "links"), &to, &to)
                .is_none()
        );
    }

    #[test]
    fn link_buttons_require_an_absolute_web_address_without_credentials() {
        for value in [
            "",
            "example.org",
            "//example.org",
            "https:///example.org",
            "https://user:pass@example.org",
            "https://a b",
            "https://example.org:99999",
            "https://example.org\n",
            "file:///tmp/test",
            "javascript:alert(1)",
            "data:text/plain,test",
        ] {
            assert!(!ButtonAction::Url(value.into()).valid());
        }
        assert!(!ButtonAction::Url(format!("https://example.org/{}", "b".repeat(2048))).valid());
        assert!(ButtonAction::Url("http://example.org/a#test".into()).valid());
    }

    #[tokio::test]
    async fn only_one_live_matched_self_tap_returns_the_saved_label_and_data() {
        let fixture = CallFixture::new().await.unwrap();
        let (_, service) = open(TextOptions {
            self_chat: true,
            ..Default::default()
        });
        service.register(fixture.client());
        let phone = fixture.client().pn().unwrap().to_non_ad();
        let lid = fixture.client().lid().unwrap().to_non_ad();
        for id in ["old", "card"] {
            service.inbox.cards.remember(
                id.into(),
                phone.clone(),
                Buttons::new("Q".into(), choices()).unwrap().encode(id).1,
            );
        }
        let deliver = |sender: &Jid, offline, token, quoted| {
            let mut info = direct();
            info.source.is_from_me = true;
            info.source.sender = sender.clone();
            info.source.chat = sender.to_non_ad();
            info.is_offline = offline;
            incoming(&received(info, test_reply(token, quoted)), &service.inbox)
        };
        assert!(deliver(&Jid::pn("12025550123"), false, "rk:card:1", "card").is_none());
        assert!(deliver(&lid, true, "rk:card:1", "card").is_none());
        for (token, quoted) in [
            ("rk:old:0", "old"),
            ("rk:card:1", "wrong"),
            ("rk:card:2", "card"),
            ("forged", "card"),
        ] {
            assert!(deliver(&lid, false, token, quoted).is_none());
        }
        let reply = deliver(&lid, false, "rk:card:1", "card").unwrap();
        assert_eq!(reply.body, "Café ☕");
        assert_eq!(
            reply.button_reply,
            Some(("card".into(), "private.callback".into()))
        );
        assert!(reply.poll_id.is_none());
        assert!(deliver(&lid, false, "rk:card:0", "card").is_none());
        fixture.shutdown().await.unwrap();
    }
}

//! Self-chat polls and reactions to self, private or group messages.

use std::sync::{Arc, Mutex};

use whatsapp_rust::{
    MessageId, MessageRef, MessageSecret,
    async_channel::{self, Sender},
    prelude::{Client, Event, EventHandler, EventInterest, EventKind, Jid, Server},
    wacore::poll::{self, PollVoteCiphertext},
    waproto::whatsapp::message::PollUpdateMessage,
};

use super::{Inbox, Outcome};
use crate::Error;

pub(super) struct ReactionTarget {
    pub chat: Jid,
    pub sender: Jid,
    pub from_me: bool,
}

pub(super) enum Interaction {
    Poll {
        question: String,
        choices: Vec<String>,
    },
    Reaction {
        id: MessageId,
        emoji: String,
        target: Option<ReactionTarget>,
    },
}

impl Interaction {
    pub(super) fn poll(question: String, choices: Vec<String>) -> Result<Self, Error> {
        if question.trim().is_empty()
            || question.chars().count() > 255
            || !(2..=12).contains(&choices.len())
            || choices.iter().enumerate().any(|(i, choice)| {
                choice.trim().is_empty()
                    || choice.chars().count() > 100
                    || choices.iter().take(i).any(|previous| previous == choice)
            })
        {
            return Err(Error::Invalid("Invalid WhatsApp poll"));
        }
        Ok(Self::Poll { question, choices })
    }

    pub(super) fn reaction(
        id: &str,
        emoji: String,
        target: Option<ReactionTarget>,
    ) -> Result<Self, Error> {
        let id = MessageId::new(id).map_err(|_| Error::Invalid("Invalid WhatsApp message ID"))?;
        if emoji.chars().count() > 16 || emoji.chars().any(char::is_whitespace) {
            return Err(Error::Invalid("Invalid WhatsApp reaction"));
        }
        Ok(Self::Reaction { id, emoji, target })
    }

    pub(super) async fn send(self, client: &Client, inbox: &Inbox) -> Outcome {
        let to = if let Self::Reaction {
            target: Some(target),
            ..
        } = &self
        {
            if target.chat.server == Server::Group && !inbox.options.groups {
                return ("unavailable", None);
            }
            target.chat.clone()
        } else {
            if !inbox.options.self_chat {
                return ("unavailable", None);
            }
            let Some(own) = client.lid().or_else(|| client.pn()) else {
                return ("unavailable", None);
            };
            own.to_non_ad()
        };
        self.send_to(client, inbox, to).await
    }

    async fn send_to(self, client: &Client, inbox: &Inbox, to: Jid) -> Outcome {
        // The SDK assigns these IDs internally. Subscribe before creation so
        // even an ACK received during the send is available for correlation.
        let (tx, rx) = async_channel::bounded(16);
        let _subscription = client.subscribe(
            EventInterest::of(&[EventKind::ServerAck]),
            Arc::new(Acks(tx)),
        );
        let id = match self {
            Self::Reaction { id, emoji, target } => {
                let (sender, from_me) = target
                    .as_ref()
                    .map_or((&to, true), |g| (&g.sender, g.from_me));
                let Ok(target) = MessageRef::new(&to, id, Some(sender), from_me) else {
                    return ("send_failed", None);
                };
                let Ok(sent) = client.send_reaction(&target, &emoji).await else {
                    return ("send_failed", None);
                };
                sent.message_id.to_string()
            }
            Self::Poll { question, choices } => {
                let Ok(created) = client.polls().create(&to, &question, &choices, 1).await else {
                    return ("send_failed", None);
                };
                let (sent, _, secret) = created.into_parts();
                let id = sent.message_id.to_string();
                // The model can see the option labels, never the poll key.
                inbox.poll.replace(Question {
                    id: id.clone(),
                    secret,
                    choices,
                });
                id
            }
        };
        inbox.remember_send(&id);
        while let Ok((ack, rejected)) = rx.recv().await {
            if ack == id {
                if rejected {
                    inbox.poll.discard(&id);
                    return ("rejected", Some(id));
                }
                return ("acknowledged", Some(id));
            }
        }
        ("unconfirmed", Some(id))
    }
}

struct Acks(Sender<(String, bool)>);

impl EventHandler for Acks {
    fn handle_event(&self, event: Arc<Event>) {
        if let Event::ServerAck(ack) = event.as_ref()
            && ack.class.as_deref() == Some("message")
        {
            drop(self.0.try_send((ack.id.clone(), ack.error.is_some())));
        }
    }
}

struct Question {
    id: String,
    secret: MessageSecret,
    choices: Vec<String>,
}

#[derive(Default)]
pub(super) struct ActivePoll(Mutex<Option<Question>>);

impl ActivePoll {
    fn replace(&self, question: Question) {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(question);
    }

    fn discard(&self, id: &str) {
        let mut current = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        current.take_if(|question| question.id == id);
    }

    /// The caller has already verified both chat and sender as our account.
    /// Only a single authenticated vote for a known option consumes the question.
    pub(super) fn answer(
        &self,
        update: &PollUpdateMessage,
        client: &Client,
    ) -> Option<(String, String)> {
        let key = update.poll_creation_message_key.as_option()?;
        let id = key.id.as_deref()?;
        let mut active = self.0.lock().ok()?;
        let question = active.as_ref().filter(|question| question.id == id)?;
        if key.from_me == Some(false) {
            return None;
        }
        let aliases = [client.lid(), client.pn()]
            .into_iter()
            .flatten()
            .map(|jid| jid.to_non_ad().to_string())
            .collect::<Vec<_>>();
        if key
            .remote_jid
            .as_ref()
            .is_some_and(|chat| !aliases.contains(chat))
        {
            return None;
        }
        let vote = update.vote.as_option()?;
        let ciphertext = PollVoteCiphertext {
            enc_payload: vote.enc_payload.as_deref()?,
            enc_iv: vote.enc_iv.as_deref()?,
        };
        // A phone can use a different PN/LID namespace than the creator.
        let hashes = aliases.iter().find_map(|creator| {
            aliases.iter().find_map(|voter| {
                poll::decrypt_poll_vote_with_secret(
                    ciphertext,
                    question.secret.as_bytes(),
                    id,
                    creator,
                    voter,
                )
                .ok()
            })
        })?;
        let [hash] = hashes.as_slice() else {
            return None;
        };
        let choice = question
            .choices
            .iter()
            .find(|text| hash.as_slice() == poll::compute_option_hash(text))?
            .clone();
        *active = None;
        Some((id.to_owned(), choice))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::{TextOptions, inbox::incoming, open};
    use whatsapp_rust::{
        prelude::{InboundMessage, Jid, MessageInfo},
        test_support::CallFixture,
        wacore::types::message::MessageSource,
        waproto::{protobuf::MessageField, whatsapp as wa},
    };

    #[test]
    fn choices_are_distinct_and_self_chat_is_required() {
        for choices in [
            vec!["Only"],
            vec!["No", "No"],
            vec!["Yes", " "],
            vec!["A"; 13],
        ] {
            assert!(
                Interaction::poll(
                    "Question".into(),
                    choices.into_iter().map(String::from).collect()
                )
                .is_err()
            );
        }
        let (endpoint, _service) = open(TextOptions::default());
        assert!(
            endpoint
                .self_poll("Pick?".into(), vec!["A".into(), "B".into()])
                .is_err()
        );
        assert!(endpoint.react("note", "👀".into()).is_err());
    }

    #[tokio::test]
    async fn poll_and_reaction_wait_for_their_own_server_ack() {
        use std::time::Duration;
        use tokio::time::timeout;
        use whatsapp_rust::{NodeBuilder, NodeFilter};

        let fixture = CallFixture::new().await.unwrap();
        let (_, service) = open(TextOptions {
            self_chat: true,
            ..TextOptions::default()
        });
        let client = fixture.client();
        service.register(client);
        for (action, expected) in [
            (
                Interaction::poll("Pick".into(), vec!["Tea".into(), "Coffee".into()]).unwrap(),
                "acknowledged",
            ),
            (
                Interaction::reaction("note", "👍".into(), None).unwrap(),
                "rejected",
            ),
        ] {
            let observe = client.wait_for_sent_node(NodeFilter::tag("message"));
            // The synthetic server installs sessions for its test peer only.
            let operation = action.send_to(client, &service.inbox, fixture.peer().clone());
            tokio::pin!(operation);
            let sent = tokio::select! {
                sent = timeout(Duration::from_secs(3), observe) => sent.unwrap().unwrap(),
                _ = &mut operation => panic!("finished before ACK"),
            };
            let id = sent
                .as_node_ref()
                .attrs()
                .optional_string("id")
                .unwrap()
                .into_owned();
            let ack = |id: &str| {
                NodeBuilder::new("ack")
                    .attr("class", "message")
                    .attr("id", id)
            };
            fixture.inject(ack("other").build()).await.unwrap();
            assert!(
                timeout(Duration::from_millis(20), &mut operation)
                    .await
                    .is_err()
            );
            let mut response = ack(&id);
            if expected == "rejected" {
                response = response.attr("error", "403");
            }
            fixture.inject(response.build()).await.unwrap();
            assert_eq!(
                timeout(Duration::from_secs(2), operation).await.unwrap(),
                (expected, Some(id))
            );
        }
        fixture.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn private_reaction_uses_peer_chat_with_groups_and_self_chat_off() {
        use tokio::time::{Duration, timeout};
        use whatsapp_rust::NodeFilter;

        let fixture = CallFixture::new().await.unwrap();
        let (_, service) = open(TextOptions::default());
        let client = fixture.client();
        service.register(client);
        for emoji in ["👀", ""] {
            let target = ReactionTarget {
                chat: fixture.peer().to_non_ad(),
                sender: fixture.peer().to_non_ad(),
                from_me: false,
            };
            let action = Interaction::reaction("private", emoji.into(), Some(target)).unwrap();
            let observe = client.wait_for_sent_node(NodeFilter::tag("message"));
            let operation = action.send(client, &service.inbox);
            tokio::select! {
                sent = timeout(Duration::from_secs(3), observe) => {
                    let sent = sent.unwrap().unwrap();
                    let to = sent.as_node_ref().attrs().optional_jid("to").unwrap();
                    assert_eq!(to.to_non_ad(), fixture.peer().to_non_ad());
                },
                _ = operation => panic!("private reaction did not wait for ACK"),
            }
        }
        fixture.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn only_the_first_live_self_vote_for_the_current_question_is_delivered() {
        let fixture = CallFixture::new().await.unwrap();
        let (_, service) = open(TextOptions {
            self_chat: true,
            ..TextOptions::default()
        });
        service.register(fixture.client());
        let lid = fixture.client().lid().unwrap().to_non_ad();
        let phone = fixture.client().pn().unwrap().to_non_ad();
        let secret = [17; 32];
        service.inbox.poll.replace(Question {
            id: "poll".into(),
            secret: MessageSecret::from_bytes(secret),
            choices: vec!["A".into(), "Café".into()],
        });
        let vote = |id: &str, names: &[&str], key: &[u8; 32]| {
            let hashes: Vec<_> = names
                .iter()
                .map(|name| poll::compute_option_hash(name).to_vec())
                .collect();
            let (ciphertext, iv) = poll::encrypt_poll_vote_with_secret(
                &hashes,
                key,
                id,
                &lid.to_string(),
                &phone.to_string(),
            )
            .unwrap();
            let mut target = wa::MessageKey::default();
            target.remote_jid = Some(phone.to_string());
            target.id = Some(id.into());
            target.from_me = Some(true);
            let mut value = wa::message::PollEncValue::default();
            value.enc_payload = Some(ciphertext);
            value.enc_iv = Some(iv.to_vec());
            let mut update = PollUpdateMessage::default();
            update.poll_creation_message_key = MessageField::some(target);
            update.vote = MessageField::some(value);
            let mut envelope = wa::Message::default();
            envelope.poll_update_message = MessageField::some(update);
            envelope
        };
        let deliver = |sender: &Jid, offline, message| {
            let info = MessageInfo {
                source: MessageSource {
                    sender: sender.clone(),
                    chat: sender.to_non_ad(),
                    is_from_me: true,
                    ..Default::default()
                },
                is_offline: offline,
                id: "vote".into(),
                ..Default::default()
            };
            let item = InboundMessage::builder()
                .info(Arc::new(info))
                .message(Arc::new(message))
                .build();
            incoming(&item, &service.inbox)
        };
        let valid = || vote("poll", &["Café"], &secret);
        assert!(deliver(&Jid::pn("12025550123"), false, valid()).is_none());
        assert!(deliver(&phone, true, valid()).is_none());
        for bad in [
            vote("old", &["Café"], &secret),
            vote("poll", &["unknown"], &secret),
            vote("poll", &["Café"], &[18; 32]),
            vote("poll", &[], &secret),
            vote("poll", &["Café", "A"], &secret),
        ] {
            assert!(deliver(&phone, false, bad).is_none());
        }
        let selection = deliver(&phone, false, valid()).unwrap();
        assert_eq!(selection.poll_id.as_deref(), Some("poll"));
        assert_eq!(selection.body, "Café");
        assert!(deliver(&phone, false, valid()).is_none());
        fixture.shutdown().await.unwrap();
    }
}

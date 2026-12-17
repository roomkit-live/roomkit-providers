//! Validate outbound actions before queueing. A write completes only after
//! the matching acknowledgement, with no retry on an uncertain outcome.
use std::time::Duration;
use tokio::{sync::oneshot, time::timeout};
use tokio_util::sync::CancellationToken;
use whatsapp_rust::{
    NodeFilter,
    prelude::{Client, Jid, MessageBuilderExt, SendOptions, SendRequest, Server},
    waproto::whatsapp::Message,
};

use super::{
    ButtonAction, Endpoint, Inbox, Outcome, PendingText,
    buttons::Buttons,
    context::Quote,
    interaction::{Interaction, ReactionTarget},
    voice,
};
use crate::{
    Error,
    address::{self, group_address, user_address},
    ready_for,
};

pub(crate) struct Request {
    pub(super) content: Outgoing,
    result: oneshot::Sender<Outcome>,
}

pub(super) enum Outgoing {
    Message(Jid, Body),
    Interaction(Interaction),
}

pub(super) enum Body {
    Text(String),
    Reply(Quote, String),
    Buttons(Buttons),
    Voice(voice::Voice),
}

impl Request {
    pub(crate) fn new(to: Jid, body: String) -> Result<(Self, PendingText), Error> {
        if body.trim().is_empty() {
            return Err(Error::Invalid("Empty WhatsApp message"));
        }
        Ok(Self::prepare(Outgoing::Message(to, Body::Text(body))))
    }

    fn prepare(content: Outgoing) -> (Self, PendingText) {
        let (result, pending) = PendingText::channel(None);
        (Self { content, result }, pending)
    }

    pub(crate) async fn dispatch(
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
        let outcome = if ready_for(client, account) {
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
            if !ready_for(client, account) {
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

impl Endpoint {
    pub(crate) fn submit(&self, recipient: &str, body: String) -> Result<PendingText, Error> {
        let to = address::recipient(recipient, self.groups)
            .ok_or(Error::Invalid("Invalid WhatsApp recipient"))?;
        let (request, pending) = Request::new(to, body)?;
        self.enqueue(request, pending)
    }

    pub(crate) fn voice_note(
        &self,
        recipient: &str,
        pcm: &[u8],
        rate: u32,
    ) -> Result<PendingText, Error> {
        let to = address::recipient(recipient, false)
            .ok_or(Error::Invalid("Invalid private recipient"))?;
        let note = voice::Voice::new(pcm, rate)?;
        let (request, pending) = Request::prepare(Outgoing::Message(to, Body::Voice(note)));
        self.enqueue(request, pending)
    }

    pub(crate) fn reply(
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

    pub(crate) fn react_to_group(
        &self,
        chat: &str,
        sender: &str,
        id: &str,
        emoji: String,
    ) -> Result<PendingText, Error> {
        let (chat, quote) = self.group_quote(chat, sender, id)?;
        self.react_to_message(chat, sender, id, emoji, quote.from_me)
    }

    pub(crate) fn react_to_private(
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

    pub(crate) fn buttons(
        &self,
        recipient: &str,
        body: String,
        buttons: Vec<(String, ButtonAction)>,
    ) -> Result<PendingText, Error> {
        let to = address::recipient(recipient, false)
            .ok_or(Error::Invalid("Invalid WhatsApp recipient"))?;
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

    pub(crate) fn self_poll(
        &self,
        question: String,
        choices: Vec<String>,
    ) -> Result<PendingText, Error> {
        self.interact(Interaction::poll(question, choices)?)
    }

    pub(crate) fn react(&self, id: &str, emoji: String) -> Result<PendingText, Error> {
        self.interact(Interaction::reaction(id, emoji, None)?)
    }
}

#[cfg(test)]
mod tests;

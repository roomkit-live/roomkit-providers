//! Keep bounded signaling state for UDP retries after media sockets close.
use super::{
    ACK_TIMEOUT, Active, Calling, ChannelError, Endpoint, Instant, Message, SocketAddr, signaling,
};
use aiosipua::{call::OutgoingCall, dialog, headers::Address, wire::StartLine};
use std::collections::VecDeque;

const KEEP: usize = 128;

struct Ended {
    until: Instant,
    peer: SocketAddr,
    invite: Message,
    rejection: Option<Message>,
    bye: Option<(Message, Message)>,
}

struct Cancelled {
    until: Instant,
    peer: SocketAddr,
    call: OutgoingCall,
    ack: Option<Message>,
}

#[derive(Default)]
pub(super) struct History {
    ended: VecDeque<Ended>,
    cancelled: VecDeque<Cancelled>,
}

fn trim(invite: &mut Message) {
    invite.body = Vec::new();
    invite.headers.retain(|(name, _)| {
        ["call-id", "from", "via", "cseq"]
            .iter()
            .any(|h| h.eq_ignore_ascii_case(aiosipua::wire::expand(name)))
    });
}

impl History {
    pub(super) fn record(&mut self, call: &Active, bye: Option<(Message, Message)>) {
        self.remember(call.peer, call.invite.clone(), bye, None);
    }

    pub(super) fn rejected(&mut self, peer: SocketAddr, invite: Message, reply: Message) {
        self.remember(peer, invite, None, Some(reply));
    }

    fn remember(
        &mut self,
        peer: SocketAddr,
        mut invite: Message,
        bye: Option<(Message, Message)>,
        rejection: Option<Message>,
    ) {
        if self.ended.len() >= KEEP {
            self.ended.pop_front();
        }
        trim(&mut invite);
        self.ended.push_back(Ended {
            until: Instant::now() + ACK_TIMEOUT,
            peer,
            rejection,
            invite,
            bye,
        });
    }

    pub(super) fn cancel(&mut self, endpoint: &Endpoint, mut out: Calling) {
        if let Ok(cancel) = dialog::cancel(&out.call.invite) {
            drop(endpoint.send(out.dial.peer, &cancel));
        }
        // CANCEL and a 2xx can cross in flight. Keep the dialog for a
        // possible ACK/BYE, without reserving a media slot or RTP sockets.
        if self.cancelled.len() >= KEEP {
            self.cancelled.pop_front();
        }
        trim(&mut out.call.invite);
        self.cancelled.push_back(Cancelled {
            until: Instant::now() + ACK_TIMEOUT,
            peer: out.dial.peer,
            call: out.call,
            ack: None,
        });
        drop(out.sockets);
        drop(out.dial.result.send(Err(
            std::io::Error::new(std::io::ErrorKind::TimedOut, "SIP invitation timed out").into(),
        )));
    }

    pub(super) fn expire(&mut self, now: Instant) {
        while self.ended.front().is_some_and(|entry| entry.until <= now) {
            self.ended.pop_front();
        }
        while self
            .cancelled
            .front()
            .is_some_and(|entry| entry.until <= now)
        {
            self.cancelled.pop_front();
        }
    }

    pub(super) fn replay(
        &self,
        endpoint: &Endpoint,
        peer: SocketAddr,
        msg: &Message,
    ) -> Result<bool, ChannelError> {
        let Some(previous) = self.ended.iter().rev().rev().find(|x| {
            x.peer == peer
                && x.invite.first("call-id") == msg.first("call-id")
                && (msg.method() != Some("INVITE") || signaling::same_transaction(&x.invite, msg))
        }) else {
            return Ok(false);
        };
        if msg.method() == Some("INVITE") {
            if let Some(response) = &previous.rejection {
                endpoint.send(peer, response)?;
            }
            return Ok(true);
        }
        if let Some((bye, response)) = &previous.bye
            && bye == msg
        {
            endpoint.send(peer, response)?;
            return Ok(true);
        }
        Ok(false)
    }

    pub(super) fn late_answer(
        &mut self,
        endpoint: &Endpoint,
        peer: SocketAddr,
        msg: &Message,
    ) -> Result<(), ChannelError> {
        let Some(out) = self.cancelled.iter_mut().find(|x| {
            x.peer == peer
                && x.call.invite.first("call-id") == msg.first("call-id")
                && signaling::same_transaction(&x.call.invite, msg)
        }) else {
            return Ok(());
        };
        let StartLine::Response { status, .. } = msg.start else {
            return Ok(());
        };
        if status >= 300 {
            return endpoint.send(peer, &signaling::rejection_ack(&out.call, msg)?);
        }
        if status < 200 || signaling::tag(msg).is_none_or(|s| s.is_empty()) {
            return Ok(());
        }
        if let Some(ack) = &out.ack {
            if signaling::tag(ack) == signaling::tag(msg) {
                endpoint.send(peer, ack)?;
            }
            return Ok(());
        }
        let (_, request) = out
            .call
            .receive(msg, &endpoint.route(peer)?.via(), false, None)?;
        if let Some(ack) = request {
            endpoint.send(peer, &ack)?;
            out.ack = Some(ack);
            out.call.answer = None;
            if let Some(contact) = msg.first("contact") {
                out.call.dialog.remote_target = Address::parse(contact).uri.to_string();
            }
            endpoint.hangup(peer, &mut out.call.dialog)?;
        }
        Ok(())
    }
}

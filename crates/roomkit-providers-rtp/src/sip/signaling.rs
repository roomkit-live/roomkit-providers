use super::{Dial, SipVoiceBackendOptions, media};
use crate::transport::Sockets;
use aiosipua::{
    call::{IncomingCall, OutgoingCall},
    dialog::{Dialog, via},
    headers::{Address, Via, cseq},
    signaling::Retransmit,
    transaction,
    wire::{Message, StartLine},
};
use roomkit::{ChannelError, model::ChannelId};
use std::{
    net::{SocketAddr, UdpSocket},
    time::Duration,
};
use tokio::time::Instant;
use uuid::Uuid;

pub(super) struct Endpoint {
    pub socket: UdpSocket,
    pub local: SocketAddr,
    pub options: SipVoiceBackendOptions,
}
impl Endpoint {
    pub(super) fn advertised(&self) -> SocketAddr {
        let mut address = self.local;
        if let Some(ip) = self.options.advertised_ip {
            address.set_ip(ip);
        }
        address
    }

    pub(super) fn via(&self) -> Via {
        via(
            &self.advertised().ip().to_string(),
            self.local.port().into(),
            "UDP",
            &format!("z9hG4bK{}", Uuid::new_v4().simple()),
        )
    }
    pub(super) fn send(&self, peer: SocketAddr, msg: &Message) -> Result<(), ChannelError> {
        self.socket.send_to(&msg.encode()?, peer)?;
        Ok(())
    }
    pub(super) fn hangup(&self, peer: SocketAddr, dialog: &mut Dialog) -> Result<(), ChannelError> {
        self.send(peer, &dialog.hangup(&self.via())?)
    }
    pub(super) fn invite(&self, dial: &Dial) -> Result<(OutgoingCall, Sockets), ChannelError> {
        if dial.peer.ip() != self.local.ip() || dial.peer.port() == 0 || dial.peer == self.local {
            return Err("invalid direct SIP destination".into());
        }
        for uri in [&dial.to, &dial.from] {
            if !uri.starts_with("sip:")
                || uri.contains(['<', '>'])
                || uri.chars().any(|ch| ch.is_control() || ch.is_whitespace())
            {
                return Err("invalid SIP URI".into());
            }
        }
        let options = &dial.options;
        ChannelId::new(&options.channel_id)?;
        if options.timeout.is_zero()
            || Instant::now().checked_add(options.timeout).is_none()
            || !self.options.supported_codecs.contains(&options.codec)
        {
            return Err("invalid dial timeout or unsupported codec".into());
        }
        let sockets = self.options.allocator().bind(self.options.local_rtp_ip)?;
        let offer = media::offer(&self.options, &sockets, options.codec)?;
        let dialog = Dialog::outgoing(&token(), &token(), &dial.from, &dial.to);
        let mut call = OutgoingCall::new(dialog, &self.via(), Some(&offer))?;
        call.invite.set("Contact", &self.contact());
        for (name, value) in &options.extra_headers {
            if !name.get(..2).is_some_and(|v| v.eq_ignore_ascii_case("x-"))
                || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
                || value.chars().any(char::is_control)
            {
                return Err("invalid SIP extension header".into());
            }
            call.invite.set(name, value);
        }
        self.send(dial.peer, &call.invite)?;
        Ok((call, sockets))
    }
    pub(super) fn contact(&self) -> String {
        format!("<sip:roomkit@{}>", self.advertised())
    }
}

pub(super) fn token() -> String {
    Uuid::new_v4().simple().to_string()
}

pub(super) fn parse(bytes: &[u8], peer: SocketAddr) -> Option<Message> {
    let (mut msg, len) = Message::parse_with_length(bytes).ok()?;
    if !msg.missing_required().is_empty()
        || msg.body.len() != len
        || msg
            .first("content-length")
            .is_some_and(|value| value.parse::<usize>() != Ok(len))
        || msg.first("call-id")?.is_empty()
        || msg.sequence()? < 0
        || msg.method()? != cseq(msg.first("cseq")?).1
        || transaction::key(&msg).is_none()
    {
        return None;
    }
    if matches!(msg.start, StartLine::Request { .. }) {
        msg.stamp_via(&peer.ip().to_string(), peer.port().into());
    }
    Some(msg)
}

pub(super) fn same_transaction(original: &Message, msg: &Message) -> bool {
    original.sequence() == msg.sequence()
        && transaction::key(original) == transaction::key(msg)
        && original.first("from") == msg.first("from")
}

pub(super) fn rejection_ack(call: &OutgoingCall, msg: &Message) -> Result<Message, ChannelError> {
    let via = Via::parse(call.invite.first("via").ok_or("missing Via")?);
    let mut ack = call
        .dialog
        .ack(&via, call.invite.sequence().ok_or("missing CSeq")?);
    ack.set("To", msg.first("to").ok_or("missing To")?);
    Ok(ack)
}

pub(super) fn tag(msg: &Message) -> Option<String> {
    Address::parse(msg.first("to")?).tag().map(str::to_owned)
}

pub(super) struct Retry {
    next: Option<Instant>,
    intervals: Retransmit,
    pub deadline: Instant,
}

impl Retry {
    pub(super) fn new(timeout: Duration) -> Self {
        Self::until(Instant::now() + timeout)
    }
    pub(super) fn until(deadline: Instant) -> Self {
        let now = Instant::now();
        let mut retry = Self {
            next: None,
            intervals: Retransmit::default(),
            deadline,
        };
        retry.advance(now);
        retry
    }
    fn advance(&mut self, now: Instant) {
        self.next = self
            .intervals
            .next()
            .map(|s| now + Duration::from_secs_f64(s));
    }
    pub(super) fn due(&mut self, now: Instant) -> bool {
        if self.next.is_some_and(|t| t <= now) {
            self.advance(now);
            return true;
        }
        false
    }
    pub(super) fn provisional(&mut self) {
        self.next = None;
    }
}

pub(super) struct Answering {
    pub peer: SocketAddr,
    pub call: IncomingCall,
    pub media: media::Media,
    pub answer: Message,
    pub retry: Retry,
}

pub(super) struct Calling {
    pub dial: Dial,
    pub call: OutgoingCall,
    pub sockets: Sockets,
    pub retry: Retry,
}

use super::{
    Command, Dial, Events, Server, SipVoiceBackendOptions,
    media::{self, Media},
    signaling::{self, Answering, Calling, Endpoint, Retry},
};
use crate::RtpVoiceBackend;
use aiosipua::{
    dialog::Dialog,
    signaling::InviteAction,
    wire::{Message, StartLine},
};
use roomkit::{
    ChannelError,
    voice::{VoiceBackend, VoiceSession},
};
use std::{collections::HashMap, net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    net::UdpSocket,
    sync::mpsc,
    time::{self, Instant},
};

mod admission;
mod history;
mod incoming;
mod outgoing;
mod refresh;
mod transfer;
mod watchdog;

const ACK_TIMEOUT: Duration = Duration::from_secs(32);
struct Active {
    peer: SocketAddr,
    dialog: Dialog,
    session: Arc<VoiceSession>,
    invite: Message,
    reply: Message,
    incoming: bool,
    established: Instant,
    refresh: Option<refresh::Refresh>,
    transfer: Option<transfer::Transfer>,
}

struct Worker {
    endpoint: Endpoint,
    rtp: Arc<RtpVoiceBackend>,
    events: Arc<Events>,
    answering: HashMap<String, Answering>,
    calling: HashMap<String, Calling>,
    active: HashMap<String, Active>,
    registrar: super::registration::Registrar,
    history: history::History,
    admissions: admission::Admissions,
    challenges: super::auth::Challenges,
}

pub(super) fn start(
    options: SipVoiceBackendOptions,
    rtp: Arc<RtpVoiceBackend>,
    events: Arc<Events>,
) -> Result<Server, ChannelError> {
    let socket = std::net::UdpSocket::bind(options.local_sip_addr)?;
    socket.set_nonblocking(true)?;
    let address = socket.local_addr()?;
    let receiver = UdpSocket::from_std(socket.try_clone()?)?;
    let worker = Worker {
        endpoint: Endpoint {
            socket,
            local: address,
            options,
        },
        rtp,
        events,
        answering: HashMap::new(),
        calling: HashMap::new(),
        active: HashMap::new(),
        history: history::History::default(),
        registrar: super::registration::Registrar::default(),
        admissions: admission::Admissions::default(),
        challenges: super::auth::Challenges::default(),
    };
    let (commands, rx) = mpsc::channel(32);
    let task = tokio::spawn(worker.run(receiver, rx));
    Ok(Server {
        address,
        commands,
        task,
    })
}

impl Worker {
    async fn run(mut self, socket: UdpSocket, mut commands: mpsc::Receiver<Command>) {
        use futures_util::StreamExt;
        let mut buffer = vec![0; 65536];
        let mut timer = time::interval(Duration::from_millis(50));
        timer.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                verdict = self.admissions.checks.next(), if !self.admissions.checks.is_empty() => {
                    if let Some(Some((id, refusal))) = verdict && self.decided(id,refusal).is_err(){
                        tracing::debug!("Failed to answer a pending invitation");
                    }
                }
                command = commands.recv() => match command {
                    Some(Command::Register(account)) => self.registrar.register(&self.endpoint,*account),
                    Some(Command::Dial(dial)) => self.dial(*dial),
                    Some(Command::Transfer(request)) => self.transfer(request),
                    Some(Command::Hangup(session,reason, result)) => {
                        let outcome = self.hangup(&session,reason.as_deref()).await;
                        self.events.realtime.release(&session);
                        drop(result.send(outcome));
                    }
                    Some(Command::Close) | None => break,
                },
                received = socket.recv_from(&mut buffer) => match received {
                    Ok((n, peer)) if self.endpoint.accepts(peer) => {
                        if let Some(msg) = buffer.get(..n).and_then(|b| signaling::parse(b, peer))
                            && self.message(peer, msg).await.is_err() {
                            tracing::debug!("Discarding invalid SIP message or failed response");
                        }
                    }
                    Ok(_) => (),
                    Err(_) => break,
                },
                _ = timer.tick() => {
                    self.expire();
                    self.expire_calls().await;
                },
            }
        }
        for call in self.active.values_mut() {
            drop(self.endpoint.hangup(call.peer, &mut call.dialog));
        }
        for (_, out) in self.calling.drain() {
            self.endpoint.cancel(out, "SIP backend closed");
        }
        for (_, mut inc) in self.answering.drain() {
            drop(self.endpoint.hangup(inc.peer, &mut inc.call.dialog));
        }
        drop(self.rtp.close().await);
        for call in self.active.values() {
            self.events.realtime.release(&call.session);
        }
        self.registrar.close(&self.endpoint, &socket).await;
    }

    fn full(&self) -> bool {
        let max = self.endpoint.options.max_sessions;
        max > 0 && self.active.len() + self.answering.len() + self.calling.len() >= max
    }

    fn expire(&mut self) {
        let now = Instant::now();
        for active in self.active.values_mut() {
            active.tick_refresh(&self.endpoint, now);
            if let Some(transfer) = &mut active.transfer {
                transfer.tick(&self.endpoint, active.peer, now);
            }
        }
        self.registrar.tick(&self.endpoint, now);
        self.history.expire(now);
        self.challenges.expire(now);
        self.answering.retain(|_, inc| {
            if now >= inc.retry.deadline {
                drop(self.endpoint.hangup(inc.peer, &mut inc.call.dialog));
                return false;
            }
            if inc.retry.due(now) {
                drop(self.endpoint.send(inc.peer, &inc.answer));
            }
            true
        });
        let expired = self.calling.extract_if(|_, out| {
            if now >= out.retry.deadline || out.dial.result.is_closed() {
                return true;
            }
            if out.retry.due(now) {
                drop(self.endpoint.send(out.dial.peer, &out.call.invite));
            }
            false
        });
        for (_, out) in expired {
            self.history.cancel(&self.endpoint, out);
        }
    }

    async fn message(&mut self, peer: SocketAddr, msg: Message) -> Result<(), ChannelError> {
        let id = msg.first("call-id").ok_or("missing call ID")?.to_owned();
        if matches!(msg.start, StartLine::Request { .. })
            && self.history.replay(&self.endpoint, peer, &msg)?
        {
            return Ok(());
        }
        match (&msg.start, msg.method()) {
            (StartLine::Response { .. }, Some("REGISTER")) => {
                self.registrar.receive(&self.endpoint, peer, &msg);
                Ok(())
            }
            (StartLine::Request { .. }, Some("INVITE")) => self.invite(id, peer, msg),
            (StartLine::Request { .. }, Some("CANCEL")) => self.cancel_pending(&id, peer, &msg),
            (StartLine::Request { .. }, Some("ACK")) => self.confirm(&id, peer, &msg),
            (StartLine::Request { .. }, Some("NOTIFY")) => self.notify(&id, peer, &msg),
            (StartLine::Response { status, .. }, Some("REFER")) => {
                self.refer_response(&id, peer, &msg, *status);
                Ok(())
            }
            (StartLine::Request { .. }, Some("BYE")) => self.bye(&id, peer, &msg).await,
            (StartLine::Response { status, .. }, Some("INVITE")) => {
                self.response(&id, peer, &msg, *status).await
            }
            _ => Ok(()),
        }
    }

    async fn bye(&mut self, id: &str, peer: SocketAddr, msg: &Message) -> Result<(), ChannelError> {
        let Some(active) = self.active.get_mut(id).filter(|x| x.peer == peer) else {
            return Ok(());
        };
        let status = active.dialog.validate(msg).err().unwrap_or(200);
        let reply = active.dialog.response(msg, status.into(), "", None);
        let result = self.endpoint.send(peer, &reply);
        if status == 200 {
            let call = self.active.remove(id).ok_or("missing SIP dialog")?;
            self.history.record(&call, Some((msg.clone(), reply)));
            let reason = msg.first("reason").unwrap_or_default();
            if reason.len() <= 1024 && !reason.chars().any(char::is_control) {
                crate::lock(&call.session.metadata).insert("sip_bye_reason".into(), reason.into());
            }
            self.rtp.disconnect(&call.session).await?;
            for callback in self.events.disconnected.snapshot() {
                callback(Arc::clone(&call.session));
            }
        }
        result
    }

    async fn hangup(
        &mut self,
        session: &Arc<VoiceSession>,
        reason: Option<&str>,
    ) -> Result<(), ChannelError> {
        let Some((_, mut active)) = self
            .active
            .extract_if(|_, x| Arc::ptr_eq(session, &x.session))
            .next()
        else {
            return Ok(());
        };
        self.history.record(&active, None);
        let result = self
            .endpoint
            .hangup_with_reason(active.peer, &mut active.dialog, reason);
        self.rtp.disconnect(session).await?;
        result
    }
}

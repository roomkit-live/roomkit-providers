use super::super::auth::strip_credentials;
use super::{
    Active, Calling, ChannelError, Dial, Endpoint, InviteAction, Media, Message, Retry, SocketAddr,
    Worker, signaling,
};
use aiosipua::headers::Address;
use std::sync::Arc;

impl Endpoint {
    fn authenticate(&self, out: &mut Calling, challenge: &Message) -> Result<(), ChannelError> {
        self.send(
            out.dial.peer,
            &signaling::rejection_ack(&out.call, challenge)?,
        )?;
        let auth = out
            .dial
            .options
            .auth
            .take()
            .ok_or("missing SIP credentials")?;
        // Retry the original offer with the same bound media sockets and
        // overall deadline. A new client transaction needs a fresh branch.
        let call = &mut out.call;
        let mut invite = call.invite.clone();
        let next = call.dialog.invite(&self.route(out.dial.peer)?.via())?;
        invite.set("Via", next.first("via").ok_or("missing Via")?);
        invite.set("CSeq", next.first("cseq").ok_or("missing CSeq")?);
        auth.authorize(&mut invite, challenge)?;
        self.send(out.dial.peer, &invite)?;
        call.invite = invite;
        call.dialog.remote_tag.clear();
        out.retry = Retry::until(out.retry.deadline);
        Ok(())
    }

    pub(super) fn cancel(&self, mut out: Calling, reason: &str) {
        if let Ok(cancel) = out.call.cancel() {
            drop(self.send(out.dial.peer, &cancel));
        }
        drop(out.dial.result.send(Err(reason.to_owned().into())));
    }
}

impl Worker {
    pub(super) fn dial(&mut self, dial: Dial) {
        if dial.result.is_closed() {
            return;
        }
        if self.full() {
            drop(dial.result.send(Err("SIP capacity reached".into())));
            return;
        }
        match self.endpoint.invite(&dial) {
            Ok((call, sockets)) => {
                let retry = Retry::new(dial.options.timeout);
                self.calling.insert(
                    call.dialog.call_id.clone(),
                    Calling {
                        dial,
                        call,
                        sockets,
                        retry,
                    },
                );
            }
            Err(e) => drop(dial.result.send(Err(e))),
        }
    }

    pub(super) async fn response(
        &mut self,
        id: &str,
        peer: SocketAddr,
        msg: &Message,
        status: i64,
    ) -> Result<(), ChannelError> {
        if let Some(active) = self.active.get(id) {
            if !active.incoming
                && active.peer == peer
                && (200..300).contains(&status)
                && signaling::same_transaction(&active.invite, msg)
                && signaling::tag(msg).as_deref() == Some(&active.dialog.remote_tag)
            {
                self.endpoint.send(peer, &active.reply)?;
            }
            return Ok(());
        }
        let Some(out) = self.calling.get_mut(id).filter(|x| x.dial.peer == peer) else {
            return self.history.late_answer(&self.endpoint, peer, msg);
        };
        if !signaling::same_transaction(&out.call.invite, msg) {
            return Ok(());
        }
        if (200..300).contains(&status) && signaling::tag(msg).is_none_or(|s| s.is_empty()) {
            return Ok(());
        }
        let can_authenticate = out.dial.options.auth.is_some();
        let (action, request) = out.call.receive(
            msg,
            &self.endpoint.route(peer)?.via(),
            can_authenticate,
            None,
        )?;
        if let Some(req) = &request {
            self.endpoint.send(peer, req)?;
        }
        match action {
            InviteAction::Answer => {
                let ack = request.ok_or("missing SIP acknowledgement")?;
                self.finish(id, msg, ack).await?;
            }
            InviteAction::Authenticate => {
                if let Err(e) = self.endpoint.authenticate(out, msg) {
                    let out = self.calling.remove(id).ok_or("missing outbound call")?;
                    drop(out.dial.result.send(Err(e)));
                }
            }
            InviteAction::Reject => {
                self.endpoint
                    .send(peer, &signaling::rejection_ack(&out.call, msg)?)?;
                let out = self.calling.remove(id).ok_or("missing outbound call")?;
                drop(
                    out.dial.result.send(Err(format!(
                        "Call rejected: {status} {}",
                        aiosipua::dialog::default_reason(status)
                    )
                    .into())),
                );
            }
            InviteAction::Trying | InviteAction::Ringing => out.retry.provisional(),
            InviteAction::Ignore | InviteAction::RetryInterval(_) => {}
        }
        Ok(())
    }

    async fn finish(&mut self, id: &str, msg: &Message, ack: Message) -> Result<(), ChannelError> {
        let mut out = self.calling.remove(id).ok_or("missing outbound call")?;
        strip_credentials(&mut out.call.invite);
        let mut dialog = out.call.dialog;
        if let Some(contact) = msg.first("contact") {
            dialog.remote_target = Address::parse(contact).uri.to_string();
        }
        let peer = out.dial.peer;
        if out.dial.result.is_closed() {
            return self.endpoint.hangup(peer, &mut dialog);
        }
        let result = out
            .call
            .answer
            .as_ref()
            .ok_or_else(|| ChannelError::from("missing SIP answer"))
            .and_then(|sdp| {
                Media::outgoing(&self.endpoint.options, &out.dial, id, sdp, out.sockets)
            })
            .and_then(|media| {
                self.rtp.install(
                    media.session,
                    media.transport,
                    media.receiver,
                    None,
                    self.events.calls.snapshot(),
                )
            });
        let session = match result {
            Ok(session) => session,
            Err(error) => {
                drop(out.dial.result.send(Err(error)));
                return self.endpoint.hangup(peer, &mut dialog);
            }
        };
        self.active.insert(
            id.to_owned(),
            Active {
                peer,
                dialog,
                session: Arc::clone(&session),
                invite: out.call.invite,
                reply: ack,
                incoming: false,
                refresh: None,
                transfer: None,
                established: tokio::time::Instant::now(),
            },
        );
        if out.dial.result.send(Ok(Arc::clone(&session))).is_err() {
            self.hangup(&session, None).await?;
        }
        Ok(())
    }
}

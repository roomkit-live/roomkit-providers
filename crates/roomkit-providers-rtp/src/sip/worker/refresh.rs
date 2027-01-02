//! Refresh an established dialog without publishing a second voice session.
use super::{
    ACK_TIMEOUT, Active, ChannelError, Endpoint, Instant, Message, Retry, SocketAddr, Worker,
    media, signaling,
};
use crate::media::Transport;
use aiosipua::headers::Address;

pub(super) struct Refresh {
    request: Message,
    reply: Message,
    retry: Option<Retry>,
}

impl Active {
    pub(super) fn tick_refresh(&mut self, endpoint: &Endpoint, now: Instant) {
        if let Some(refresh) = &mut self.refresh
            && let Some(retry) = &mut refresh.retry
            && now < retry.deadline
            && retry.due(now)
        {
            drop(endpoint.send(self.peer, &refresh.reply));
        }
    }

    pub(super) fn refresh_expired(&self) -> bool {
        self.refresh
            .as_ref()
            .and_then(|r| r.retry.as_ref())
            .is_some_and(|retry| Instant::now() >= retry.deadline)
    }

    fn answer_refresh(
        &mut self,
        endpoint: &Endpoint,
        request: &Message,
        transport: &Transport,
    ) -> Result<Message, ChannelError> {
        let contact = endpoint.route(self.peer)?.contact();
        let mut reply = self.dialog.response(request, 200, "", Some(&contact));
        let local = if self.incoming {
            &self.reply
        } else {
            &self.invite
        };
        let sdp = local.sdp()?.ok_or("missing local SDP")?;
        reply.set_sdp(&media::refresh_sdp(sdp, transport)?);
        if let Some(target) = request.first("contact") {
            self.dialog.remote_target = Address::parse(target).uri.to_string();
        }
        Ok(reply)
    }
}

impl Worker {
    pub(super) fn reinvite(
        &mut self,
        id: &str,
        peer: SocketAddr,
        mut msg: Message,
    ) -> Result<(), ChannelError> {
        let Some(active) = self.active.get_mut(id).filter(|a| a.peer == peer) else {
            return Ok(());
        };
        if !active.dialog.tags_match(&msg) {
            return self
                .endpoint
                .send(peer, &active.dialog.response(&msg, 481, "", None));
        }
        if let Some(previous) = &active.refresh {
            if signaling::same_transaction(&previous.request, &msg) {
                return self.endpoint.send(peer, &previous.reply);
            }
            if previous.retry.is_some() {
                let mut busy = active.dialog.response(&msg, 500, "", None);
                busy.set("Retry-After", "1");
                return self.endpoint.send(peer, &busy);
            }
        }
        if let Err(status) = active.dialog.validate(&msg) {
            return self
                .endpoint
                .send(peer, &active.dialog.response(&msg, status.into(), "", None));
        }
        let call = self
            .rtp
            .call(&active.session)
            .ok_or("missing media session")?;
        let accepted = msg.body.is_empty()
            || msg.sdp().ok().flatten().is_some_and(|sdp| {
                media::update(&self.endpoint.options, peer, &sdp, &call.transport).is_ok()
            });
        let reply = if accepted {
            active.answer_refresh(&self.endpoint, &msg, &call.transport)?
        } else {
            active
                .dialog
                .response(&msg, 488, "Not Acceptable Here", None)
        };
        let result = self.endpoint.send(peer, &reply);
        super::super::auth::strip_credentials(&mut msg);
        active.refresh = Some(Refresh {
            request: msg,
            reply,
            retry: accepted.then(|| Retry::new(ACK_TIMEOUT)),
        });
        result
    }

    pub(super) fn refresh_ack(
        &mut self,
        id: &str,
        peer: SocketAddr,
        msg: &Message,
    ) -> Result<(), ChannelError> {
        let Some(active) = self
            .active
            .get_mut(id)
            .filter(|a| a.peer == peer && a.dialog.tags_match(msg))
        else {
            return Ok(());
        };
        let Some(refresh) = &mut active.refresh else {
            return Ok(());
        };
        if refresh.request.sequence() != msg.sequence() || refresh.retry.take().is_none() {
            return Ok(());
        }
        // An INVITE with no body moves the SDP answer to the ACK.
        if refresh.request.body.is_empty()
            && let Some(answer) = msg.sdp()?
        {
            let call = self
                .rtp
                .call(&active.session)
                .ok_or("missing media session")?;
            media::update(&self.endpoint.options, peer, &answer, &call.transport)?;
        }
        Ok(())
    }
}

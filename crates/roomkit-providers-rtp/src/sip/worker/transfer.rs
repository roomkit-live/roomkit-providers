//! Correlate a single REFER subscription with its dialog and `CSeq`.
use super::super::transfer::{Outcome, Request};
use super::{
    Active, ChannelError, Endpoint, Instant, Message, Retry, SocketAddr, Worker, signaling,
};
use aiosipua::signaling::sipfrag;
use std::sync::Arc;

pub(super) struct Transfer {
    refer: Message,
    retry: Retry,
    result: Option<Outcome>,
    refused: bool,
    last_notify: Option<Message>,
}

impl Drop for Transfer {
    fn drop(&mut self) {
        // Remote BYE, local hangup and backend shutdown end the wait.
        self.finish(None);
    }
}

impl Transfer {
    fn finish(&mut self, status: Option<u16>) {
        if let Some(tx) = self.result.take() {
            drop(tx.send(Ok(status)));
        }
    }

    pub(super) fn tick(&mut self, endpoint: &Endpoint, peer: SocketAddr, now: Instant) {
        let Some(result) = &self.result else { return };
        if now >= self.retry.deadline || result.is_closed() {
            self.finish(None);
        } else if self.retry.due(now) {
            drop(endpoint.send(peer, &self.refer));
        }
    }

    fn matches_event(&self, msg: &Message) -> bool {
        let mut event = msg
            .first("event")
            .unwrap_or_default()
            .split(';')
            .map(str::trim);
        if !event
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case("refer"))
        {
            return false;
        }
        // RFC 3515 allows an omitted id on the first REFER only.
        event.all(|param| {
            let (key, value) = param.split_once('=').unwrap_or((param, ""));
            !key.trim().eq_ignore_ascii_case("id")
                || value.trim().parse::<i64>().ok() == self.refer.sequence()
        })
    }

    fn progress(&mut self, msg: &Message) -> u16 {
        if !self.matches_event(msg) || self.refused {
            return 481;
        }
        let mime = msg
            .first("content-type")
            .unwrap_or_default()
            .split(';')
            .next()
            .unwrap_or_default();
        if !mime.trim().eq_ignore_ascii_case("message/sipfrag") {
            return 415;
        }
        let body = String::from_utf8_lossy(&msg.body);
        let (code, _) = sipfrag(&body);
        if !(100..=699).contains(&code) || !body.trim_start().starts_with("SIP/2.0 ") {
            return 400;
        }
        self.retry.provisional();
        if code >= 200 {
            self.finish(u16::try_from(code).ok());
        }
        200
    }
}

impl Active {
    fn refer(&mut self, endpoint: &Endpoint, target: &str) -> Result<Message, ChannelError> {
        if self.transfer.is_some() {
            return Err("transfer already requested".into());
        }
        let route = endpoint.route(self.peer)?;
        let mut msg = self.dialog.request("REFER", &route.via())?;
        msg.set("Contact", &route.contact());
        msg.set("Refer-To", &format!("<{target}>"));
        endpoint.send(self.peer, &msg)?;
        Ok(msg)
    }
}

impl Worker {
    pub(super) fn transfer(&mut self, request: Request) {
        let Request {
            session,
            target,
            deadline,
            result,
        } = request;
        if result.is_closed() || Instant::now() >= deadline {
            drop(result.send(Ok(None)));
            return;
        }
        let Some(active) = self
            .active
            .get_mut(&session.id)
            .filter(|a| !a.incoming && Arc::ptr_eq(&a.session, &session))
        else {
            drop(result.send(Err("transfer requires an active outbound call".into())));
            return;
        };
        match active.refer(&self.endpoint, &target) {
            Ok(refer) => {
                active.transfer = Some(Transfer {
                    refer,
                    retry: Retry::until(deadline),
                    result: Some(result),
                    refused: false,
                    last_notify: None,
                });
            }
            Err(e) => drop(result.send(Err(e))),
        }
    }

    pub(super) fn refer_response(
        &mut self,
        id: &str,
        peer: SocketAddr,
        msg: &Message,
        status: i64,
    ) {
        if let Some(active) = self.active.get_mut(id)
            && active.peer == peer
            && signaling::tag(msg).as_deref() == Some(&active.dialog.remote_tag)
            && let Some(transfer) = &mut active.transfer
            && signaling::same_transaction(&transfer.refer, msg)
            && status >= 200
        {
            // A 202 acknowledges the request, not the outcome of the new call.
            transfer.retry.provisional();
            transfer.refused |= status >= 300;
        }
    }

    pub(super) fn notify(
        &mut self,
        id: &str,
        peer: SocketAddr,
        msg: &Message,
    ) -> Result<(), ChannelError> {
        let Some(active) = self.active.get_mut(id).filter(|a| a.peer == peer) else {
            return Ok(());
        };
        let dialog = &mut active.dialog;
        let Some(transfer) = &mut active.transfer else {
            return self
                .endpoint
                .send(peer, &dialog.response(msg, 481, "", None));
        };
        if let Some(reply) = &transfer.last_notify
            && dialog.tags_match(msg)
            && signaling::same_transaction(reply, msg)
        {
            return self.endpoint.send(peer, reply);
        }
        if let Err(status) = dialog.validate(msg) {
            return self
                .endpoint
                .send(peer, &dialog.response(msg, status.into(), "", None));
        }
        let status = transfer.progress(msg);
        let reply = dialog.response(msg, status.into(), "", None);
        let sent = self.endpoint.send(peer, &reply);
        transfer.last_notify = Some(reply);
        sent
    }
}

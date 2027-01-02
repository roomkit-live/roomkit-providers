//! A filter can wait on application I/O. Keep SIP transactions and
//! established calls responsive and reserve no RTP ports while it waits.
use super::{ACK_TIMEOUT, ChannelError, Message, SocketAddr, Worker, signaling};
use crate::sip::{InviteFilter, auth::Decision};
use aiosipua::{call::IncomingCall, transaction::branch};
use futures_util::{FutureExt, stream::FuturesUnordered};
use std::{collections::HashMap, future::Future, panic::AssertUnwindSafe, pin::Pin};
use tokio::{sync::oneshot, time::timeout};

type Refusal = Option<(u16, String)>;
type Check = Pin<Box<dyn Future<Output = Option<(String, Refusal)>> + Send>>;
struct Pending {
    peer: SocketAddr,
    call: IncomingCall,
    _cancel: oneshot::Sender<()>,
}
#[derive(Default)]
pub(super) struct Admissions {
    pending: HashMap<String, Pending>,
    pub checks: FuturesUnordered<Check>,
}

async fn evaluate(
    peer: SocketAddr,
    invite: Vec<u8>,
    auth: Decision,
    filter: Option<InviteFilter>,
) -> Result<Refusal, ChannelError> {
    if let Decision::Resolve(verify) = auth
        && !verify.await?
    {
        return Ok(Some((403, "Forbidden".into())));
    }
    if let Some(filter) = filter {
        let refusal = filter(peer, invite).await?;
        if let Some((code, reason)) = &refusal
            && (!(400..600).contains(code)
                || reason.is_empty()
                || reason.chars().any(char::is_control))
        {
            return Err("invalid SIP rejection".into());
        }
        return Ok(refusal);
    }
    Ok(None)
}

impl Worker {
    pub(super) fn awaiting(
        &self,
        id: &str,
        peer: SocketAddr,
        msg: &Message,
    ) -> Result<bool, ChannelError> {
        let Some(wait) = self.admissions.pending.get(id) else {
            return Ok(false);
        };
        if peer == wait.peer && signaling::same_transaction(&wait.call.invite, msg) {
            self.endpoint.send(peer, &wait.call.trying())?;
        }
        Ok(true)
    }

    pub(super) fn admit(
        &mut self,
        id: String,
        peer: SocketAddr,
        mut call: IncomingCall,
        auth: Decision,
    ) -> Result<(), ChannelError> {
        let filter = crate::lock(&self.events.filter).clone();
        if filter.is_none() && matches!(auth, Decision::Allow) {
            return self.accept_admitted(id, peer, call, false);
        }
        // Bound outstanding application work even for an unlimited listener.
        if self.admissions.checks.len() >= 128 {
            return self
                .endpoint
                .send(peer, &call.reject(503, "Service Unavailable")?);
        }
        // Application I/O may take longer than 200 ms (RFC 3261 §17.2.1).
        self.endpoint.send(peer, &call.trying())?;
        let request = call.invite.encode()?;
        let (cancel, stopped) = oneshot::channel();
        self.admissions.pending.insert(
            id.clone(),
            Pending {
                peer,
                call,
                _cancel: cancel,
            },
        );
        let work = AssertUnwindSafe(evaluate(peer, request, auth, filter)).catch_unwind();
        self.admissions.checks.push(Box::pin(async move {
            tokio::select! {
                biased;
                _=stopped=>None,
                result=timeout(ACK_TIMEOUT,work)=>Some((id,match result{
                    Ok(Ok(Ok(answer)))=>answer,
                    _=>Some((500,"Server Internal Error".into())),
                })),
            }
        }));
        Ok(())
    }

    pub(super) fn decided(&mut self, id: String, refusal: Refusal) -> Result<(), ChannelError> {
        let Some(Pending { peer, mut call, .. }) = self.admissions.pending.remove(&id) else {
            return Ok(());
        };
        if let Some((code, reason)) = refusal {
            let response = call.reject(code.into(), &reason)?;
            self.history.rejected(peer, call.invite, response.clone());
            return self.endpoint.send(peer, &response);
        }
        self.accept_admitted(id, peer, call, true)
    }

    pub(super) fn cancel_pending(
        &mut self,
        id: &str,
        peer: SocketAddr,
        msg: &Message,
    ) -> Result<(), ChannelError> {
        let Some(wait) = self.admissions.pending.get(id) else {
            return Ok(());
        };
        let original = &wait.call.invite;
        let via = |m: &Message| m.first("via").and_then(branch).map(str::to_owned);
        if wait.peer != peer
            || via(original) != via(msg)
            || msg.sequence() != original.sequence()
            || msg.first("from") != original.first("from")
        {
            return Ok(());
        }
        self.endpoint
            .send(peer, &wait.call.dialog.response(msg, 200, "", None))?;
        self.decided(id.to_owned(), Some((487, "Request Terminated".into())))
    }
}

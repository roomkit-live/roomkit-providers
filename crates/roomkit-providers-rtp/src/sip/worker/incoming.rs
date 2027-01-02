use super::super::auth::strip_credentials;
use super::{
    ACK_TIMEOUT, Active, Answering, ChannelError, Media, Message, Retry, SocketAddr, Worker, media,
    signaling,
};
use aiosipua::call::IncomingCall;
use roomkit::voice::VoiceBackend;
use std::sync::Arc;
use tokio::time::Instant;

impl Worker {
    pub(super) fn invite(
        &mut self,
        id: String,
        peer: SocketAddr,
        msg: Message,
    ) -> Result<(), ChannelError> {
        if let Some(inc) = self.answering.get(&id) {
            if inc.peer == peer && signaling::same_transaction(&inc.call.invite, &msg) {
                return self.endpoint.send(peer, &inc.answer);
            }
            return Ok(());
        }
        if let Some(active) = self.active.get(&id) {
            if active.incoming
                && active.peer == peer
                && signaling::same_transaction(&active.invite, &msg)
            {
                return self.endpoint.send(peer, &active.reply);
            }
            return self.reinvite(&id, peer, msg);
        }
        if self.awaiting(&id, peer, &msg)? {
            return Ok(());
        }
        let mut call = IncomingCall::new(msg, &signaling::token())?;
        if call.dialog.remote_tag.is_empty() || signaling::tag(&call.invite).is_some() {
            return self
                .endpoint
                .send(peer, &call.reject(481, "Call Does Not Exist")?);
        }
        let resolver = crate::lock(&self.events.resolver).clone();
        let auth = self
            .challenges
            .check(&self.endpoint.options, resolver, peer, &mut call)?;
        if let super::super::auth::Decision::Reply(reply) = auth {
            return self.endpoint.send(peer, &reply);
        }
        strip_credentials(&mut call.invite);
        self.admit(id, peer, call, auth)
    }

    pub(super) fn accept_admitted(
        &mut self,
        id: String,
        peer: SocketAddr,
        mut call: IncomingCall,
        trying_sent: bool,
    ) -> Result<(), ChannelError> {
        if self.full() {
            return self
                .endpoint
                .send(peer, &call.reject(503, "Service Unavailable")?);
        }
        let session_id = media::incoming_id(&call);
        if self.calling.contains_key(&id)
            || self.calling.contains_key(session_id)
            || self.rtp.get_session(session_id).is_some()
            || self
                .answering
                .values()
                .any(|x| x.media.session.id == session_id)
        {
            return self.endpoint.send(peer, &call.reject(486, "Busy Here")?);
        }
        self.answer(id, peer, call, trying_sent)
    }

    fn answer(
        &mut self,
        id: String,
        peer: SocketAddr,
        mut call: IncomingCall,
        trying_sent: bool,
    ) -> Result<(), ChannelError> {
        let options = &self.endpoint.options;
        let route = self.endpoint.route(peer)?;
        let Ok(sockets) = options.allocator().bind(route.media_bind) else {
            return self
                .endpoint
                .send(peer, &call.reject(503, "Service Unavailable")?);
        };
        let Ok(video) = super::super::video::Reservation::reserve(
            options,
            self.rtp.video.get(),
            call.offer.as_ref(),
            route.media_bind,
        ) else {
            return self
                .endpoint
                .send(peer, &call.reject(503, "Service Unavailable")?);
        };
        let Ok((media, sdp)) = Media::incoming(options, &call, peer, sockets, video) else {
            return self
                .endpoint
                .send(peer, &call.reject(488, "Not Acceptable Here")?);
        };
        call.contact = Some(route.contact());
        if !trying_sent {
            self.endpoint.send(peer, &call.trying())?;
        }
        let answer = call.accept(Some(&sdp))?;
        self.endpoint.send(peer, &answer)?;
        self.answering.insert(
            id,
            Answering {
                peer,
                call,
                media,
                answer,
                retry: Retry::new(ACK_TIMEOUT),
            },
        );
        Ok(())
    }

    pub(super) fn confirm(
        &mut self,
        id: &str,
        peer: SocketAddr,
        msg: &Message,
    ) -> Result<(), ChannelError> {
        if self.active.contains_key(id) {
            return self.refresh_ack(id, peer, msg);
        }
        if !self
            .answering
            .get(id)
            .is_some_and(|x| x.peer == peer && x.call.matches_ack(msg))
        {
            return Ok(());
        }
        let inc = self.answering.remove(id).ok_or("missing incoming call")?;
        let session = self.rtp.install(
            inc.media.session,
            inc.media.transport,
            inc.media.receiver,
            inc.media.video,
            self.events.calls.snapshot(),
        )?;
        self.active.insert(
            id.to_owned(),
            Active {
                peer,
                dialog: inc.call.dialog,
                session: Arc::clone(&session),
                invite: inc.call.invite,
                reply: inc.answer,
                incoming: true,
                refresh: None,
                transfer: None,
                established: Instant::now(),
            },
        );
        Ok(())
    }
}

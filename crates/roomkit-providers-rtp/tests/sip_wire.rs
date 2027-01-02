//! Direct peer tests for UDP retransmission and call isolation.
#![cfg(feature = "sip")]
use aiosipua::{
    call::OutgoingCall,
    dialog::{Dialog, via},
    headers::Via,
    sdp::{Codec, SdpMessage, Session},
    wire::{Message, StartLine},
};
use roomkit::{
    ChannelError,
    voice::{VoiceBackend, VoiceSessionState},
};
use roomkit_providers_rtp::sip::{SipVoiceBackend, SipVoiceBackendOptions};
use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};
use tokio::{net::UdpSocket, sync::mpsc, time::timeout};

#[path = "sip_wire/dialog.rs"]
mod dialog;
#[path = "sip_wire/video.rs"]
mod video;

type Result<T = ()> = std::result::Result<T, ChannelError>;
const LOCAL: Ipv4Addr = Ipv4Addr::LOCALHOST;
const WAIT: Duration = Duration::from_secs(1);
const HOST: &str = "127.0.0.1";

struct Peer {
    socket: UdpSocket,
    server: SocketAddr,
    port: i64,
}

impl Peer {
    async fn new(server: SocketAddr) -> Result<Self> {
        let socket = UdpSocket::bind((LOCAL, 0)).await?;
        let port = socket.local_addr()?.port().into();
        Ok(Self {
            socket,
            server,
            port,
        })
    }
    fn via(&self, branch: &str) -> Via {
        via(HOST, self.port, "UDP", &format!("z9hG4bK{branch}"))
    }
    fn offer(&self, id: &str, host: &str) -> Result<OutgoingCall> {
        let dialog = Dialog::outgoing(id, "local", "sip:caller@localhost", "sip:desk@localhost");
        let sdp = Session::new(host, "123").audio_offer(24000, &Codec::new(0, "PCMU", 8000), 0, 20);
        Ok(OutgoingCall::new(dialog, &self.via(id), Some(&sdp))?)
    }
    async fn send(&self, msg: &Message) -> Result {
        self.socket.send_to(&msg.encode()?, self.server).await?;
        Ok(())
    }
    async fn receive(&self) -> Result<Message> {
        let mut buf = vec![0; 65536];
        let (n, peer) = timeout(WAIT, self.socket.recv_from(&mut buf)).await??;
        assert_eq!(peer, self.server);
        Ok(Message::parse(buf.get(..n).ok_or("truncated response")?)?)
    }
    async fn response(&self, status: i64) -> Result<Message> {
        let msg = self.receive().await?;
        assert!(matches!(msg.start,StartLine::Response{status:s,..} if s==status));
        Ok(msg)
    }
}
fn phone() -> SipVoiceBackend {
    SipVoiceBackend::new(SipVoiceBackendOptions {
        local_sip_addr: (LOCAL, 0).into(),
        ..Default::default()
    })
}

#[tokio::test]
async fn duplicate_invite_ack_and_bye_produce_one_call_and_one_disconnect() -> Result {
    let desk = phone();
    let peer = Peer::new(desk.start().await?).await?;
    let (tx, mut started) = mpsc::unbounded_channel();
    let off = desk.on_call(Arc::new(move |s| drop(tx.send(s))));
    let (tx, mut ended) = mpsc::unbounded_channel();
    let stop = desk.on_call_disconnected(Arc::new(move |s| drop(tx.send(s))));
    let mut call = peer.offer("duplicate", HOST)?;
    peer.send(&call.invite).await?;
    peer.response(100).await?;
    let ok = peer.response(200).await?;
    peer.send(&call.invite).await?;
    assert_eq!(peer.response(200).await?, ok);
    let (_, ack) = call.receive(&ok, &peer.via("ack"), false, None)?;
    let ack = ack.ok_or("missing ACK")?;
    peer.send(&ack).await?;
    peer.send(&ack).await?;
    let session = timeout(WAIT, started.recv())
        .await?
        .ok_or("missing session")?;
    assert!(
        desk.send_dtmf(&session, '1', roomkit::voice::SendDtmfOptions::default())
            .is_err()
    );
    let bye = call.dialog.hangup(&peer.via("bye"))?;
    let other = Peer::new(peer.server).await?;
    other.send(&bye).await?;
    let mut wrong = bye.clone();
    wrong.set("from", "<sip:caller@localhost>;tag=other");
    peer.send(&wrong).await?;
    peer.response(481).await?;
    assert_eq!(session.state(), VoiceSessionState::Active);
    peer.send(&bye).await?;
    let final_reply = peer.response(200).await?;
    let closed = timeout(WAIT, ended.recv()).await?.ok_or("missing end")?;
    assert!(Arc::ptr_eq(&session, &closed));
    peer.send(&bye).await?;
    assert_eq!(peer.response(200).await?, final_reply);
    assert!(started.is_empty() && ended.is_empty());
    stop();
    off();
    desk.close().await?;
    Ok(())
}

#[tokio::test]
async fn rejects_misdirected_media_and_wrong_payload_mapping() -> Result {
    let desk = phone();
    let peer = Peer::new(desk.start().await?).await?;
    let call = peer.offer("elsewhere", "192.0.2.1")?;
    peer.send(&call.invite).await?;
    peer.response(488).await?;
    let mut call = peer.offer("invalid-codec", HOST)?;
    call.invite.body = String::from_utf8(call.invite.body)?
        .replace("PCMU/8000", "PCMA/8000")
        .into_bytes();
    peer.send(&call.invite).await?;
    peer.response(488).await?;
    desk.close().await?;
    Ok(())
}

#[tokio::test]
async fn media_port_exhaustion_returns_service_unavailable() -> Result {
    let held = UdpSocket::bind((LOCAL, 0)).await?;
    let p = held.local_addr()?.port() & !1;
    let desk = SipVoiceBackend::new(SipVoiceBackendOptions {
        local_sip_addr: (LOCAL, 0).into(),
        rtp_port_start: p,
        rtp_port_end: p + 1,
        ..Default::default()
    });
    let peer = Peer::new(desk.start().await?).await?;
    peer.send(&peer.offer("busy", HOST)?.invite).await?;
    peer.response(503).await?;
    desk.close().await?;
    Ok(())
}

#[tokio::test]
async fn answer_advertises_the_public_ip_without_changing_the_source_port() -> Result {
    let ip = Ipv4Addr::new(192, 0, 2, 33);
    let desk = SipVoiceBackend::new(SipVoiceBackendOptions {
        local_sip_addr: (LOCAL, 0).into(),
        advertised_ip: Some(ip.into()),
        ..Default::default()
    });
    let bound = desk.start().await?;
    let peer = Peer::new(bound).await?;
    let offer = peer.offer("incoming", HOST)?;
    peer.send(&offer.invite).await?;
    peer.response(100).await?;
    let answer = peer.response(200).await?;
    assert_eq!(
        answer.first("contact").ok_or("missing Contact")?,
        format!("<sip:roomkit@{ip}:{}>", bound.port())
    );
    let sdp = SdpMessage::parse(std::str::from_utf8(&answer.body)?)?;
    assert_eq!(sdp.origin.network.address, ip.to_string());
    assert_eq!(
        sdp.rtp_address("audio").ok_or("no audio")?.0,
        ip.to_string()
    );
    desk.close().await
}

#[tokio::test]
async fn only_the_listed_udp_peer_can_reach_digest_authentication() -> Result {
    let mut peer = Peer::new((LOCAL, 0).into()).await?;
    let desk = SipVoiceBackend::new(SipVoiceBackendOptions {
        local_sip_addr: (LOCAL, 0).into(),
        trusted_peers: Some(vec![peer.socket.local_addr()?]),
        auth_users: [("desk".into(), uuid::Uuid::new_v4().to_string())].into(),
        ..Default::default()
    });
    peer.server = desk.start().await?;
    let stranger = Peer::new(peer.server).await?;
    let invite = peer.offer("check", HOST)?.invite;
    stranger.send(&invite).await?;
    peer.send(&invite).await?;
    peer.response(401).await?;
    let mut data = [0; 2048];
    assert!(
        timeout(
            Duration::from_millis(150),
            stranger.socket.recv_from(&mut data)
        )
        .await
        .is_err()
    );
    desk.close().await
}

#[tokio::test]
async fn wildcard_listener_advertises_its_route_and_accepts_a_listed_relay() -> Result {
    let mut peer = Peer::new((LOCAL, 0).into()).await?;
    let relay = Ipv4Addr::new(127, 0, 0, 2);
    let desk = SipVoiceBackend::new(SipVoiceBackendOptions {
        local_sip_addr: (Ipv4Addr::UNSPECIFIED, 0).into(),
        trusted_peers: Some(vec![peer.socket.local_addr()?]),
        trusted_media_ips: Some(vec![relay.into()]),
        ..Default::default()
    });
    peer.server = (LOCAL, desk.start().await?.port()).into();
    peer.send(&peer.offer("unlisted", "192.0.2.1")?.invite)
        .await?;
    peer.response(488).await?;
    peer.send(&peer.offer("relay", &relay.to_string())?.invite)
        .await?;
    peer.response(100).await?;
    let answer = peer.response(200).await?;
    assert_eq!(
        answer.first("contact").ok_or("missing Contact")?,
        format!("<sip:roomkit@{}>", peer.server)
    );
    let sdp = SdpMessage::parse(std::str::from_utf8(&answer.body)?)?;
    assert_eq!(sdp.rtp_address("audio").ok_or("no audio")?.0, HOST);
    desk.close().await
}

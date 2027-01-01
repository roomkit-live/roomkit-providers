//! SIP account lookup, challenge and registration lifecycle on loopback.
#![cfg(feature = "sip")]
use aiosipua::{
    dialog::Dialog,
    headers::{Auth, Via},
    wire::Message,
};
use roomkit::{ChannelError, voice::VoiceBackend};
use roomkit_providers_rtp::sip::{
    DialOptions, RegisterOptions, SipDigestAuth, SipVoiceBackend, SipVoiceBackendOptions,
};
use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};
use tokio::{net::UdpSocket, sync::mpsc, time::timeout};
use uuid::Uuid;

type Result<T = ()> = std::result::Result<T, ChannelError>;
const LOCAL: Ipv4Addr = Ipv4Addr::LOCALHOST;
const WAIT: Duration = Duration::from_secs(2);
const TO: &str = "sip:desk@127.0.0.1";
const FROM: &str = "sip:caller@127.0.0.1";

fn options() -> SipVoiceBackendOptions {
    SipVoiceBackendOptions {
        local_sip_addr: (LOCAL, 0).into(),
        ..Default::default()
    }
}
fn credentials(password: &str) -> DialOptions {
    DialOptions {
        auth: Some(SipDigestAuth::new("caller", password)),
        timeout: WAIT,
        ..Default::default()
    }
}

#[tokio::test]
async fn authentication_precedes_session_admission_and_resolver_wins() -> Result {
    let password = Uuid::new_v4().to_string();
    let config = SipVoiceBackendOptions {
        auth_users: [("caller".into(), password.clone())].into(),
        max_sessions: 1,
        ..options()
    };
    assert!(!format!("{config:?}").contains(&password));
    assert!(!format!("{:?}", credentials(&password)).contains(&password));
    let desk = SipVoiceBackend::new(config);
    let caller = SipVoiceBackend::new(options());
    assert!(!caller.has_auth() && desk.has_auth());
    let (tx, mut sessions) = mpsc::unbounded_channel();
    let off = desk.on_call(Arc::new(move |s| drop(tx.send(s))));
    let addr = desk.start().await?;
    caller.start().await?;
    let missing = caller
        .dial(
            TO,
            FROM,
            addr,
            DialOptions {
                timeout: WAIT,
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert!(missing.to_string().contains("401"));
    let temporary = Uuid::new_v4().to_string();
    let dynamic = temporary.clone();
    desk.set_auth_resolver(Some(Arc::new(move |user| {
        (user == "caller").then(|| dynamic.clone())
    })));
    let denied = caller
        .dial(TO, FROM, addr, credentials(&password))
        .await
        .unwrap_err();
    assert!(denied.to_string().contains("403"));
    assert!(sessions.is_empty());
    for value in [&temporary, &password] {
        let (tx, mut ends) = mpsc::unbounded_channel();
        let stop = desk.on_call_disconnected(Arc::new(move |s| drop(tx.send(s))));
        let call = caller.dial(TO, FROM, addr, credentials(value)).await?;
        let remote = timeout(WAIT, sessions.recv())
            .await?
            .ok_or("missing session")?;
        assert_eq!(call.id, remote.id);
        caller.disconnect(&call).await?;
        assert!(Arc::ptr_eq(
            &remote,
            &timeout(WAIT, ends.recv()).await?.ok_or("missing BYE")?
        ));
        stop();
        desk.set_auth_resolver(Some(Arc::new(|_| None)));
    }
    off();
    desk.close().await?;
    caller.close().await?;
    Ok(())
}

struct Peer(UdpSocket);
impl Peer {
    async fn new() -> Result<Self> {
        Ok(Self(UdpSocket::bind((LOCAL, 0)).await?))
    }
    async fn recv(&self) -> Result<(Message, SocketAddr)> {
        let mut data = vec![0; 65536];
        let (n, src) = timeout(WAIT, self.0.recv_from(&mut data)).await??;
        Ok((Message::parse(data.get(..n).ok_or("short packet")?)?, src))
    }
    async fn reply(
        &self,
        request: &Message,
        peer: SocketAddr,
        status: i64,
        header: (&str, &str),
    ) -> Result {
        let dialog = Dialog::incoming(request, None, None, || "desk".into())?;
        let mut response = dialog.response(request, status, "", None);
        response.set(header.0, header.1);
        self.0.send_to(&response.encode()?, peer).await?;
        Ok(())
    }
}

#[tokio::test]
async fn proxy_retry_preserves_offer_and_call_id_then_stops() -> Result {
    let phone = SipVoiceBackend::new(options());
    phone.start().await?;
    let peer = Peer::new().await?;
    let password = Uuid::new_v4().to_string();
    let dial = phone.dial(TO, FROM, peer.0.local_addr()?, credentials(&password));
    let proxy = async {
        let (invite, src) = peer.recv().await?;
        assert!(invite.first("proxy-authorization").is_none());
        let challenge = format!(
            r#"Digest realm="local", nonce="{}", algorithm=SHA-256, qop="auth""#,
            Uuid::new_v4()
        );
        peer.reply(&invite, src, 407, ("Proxy-Authenticate", &challenge))
            .await?;
        let (ack, _) = peer.recv().await?;
        assert_eq!(ack.method(), Some("ACK"));
        let (retry, _) = peer.recv().await?;
        assert_eq!(invite.body, retry.body);
        assert_eq!(invite.first("call-id"), retry.first("call-id"));
        assert_eq!(retry.sequence(), Some(2));
        assert_ne!(
            Via::parse(invite.first("via").ok_or("missing via")?).branch(),
            Via::parse(retry.first("via").ok_or("missing via")?).branch()
        );
        let auth = Auth::parse(
            retry
                .first("proxy-authorization")
                .ok_or("missing proxy credentials")?,
        );
        assert!(
            auth.params
                .contains(&("algorithm".into(), "SHA-256".into()))
        );
        assert!(auth.params.contains(&("qop".into(), "auth".into())));
        assert!(retry.first("authorization").is_none());
        peer.reply(&retry, src, 407, ("Proxy-Authenticate", &challenge))
            .await?;
        assert_eq!(peer.recv().await?.0.method(), Some("ACK"));
        Result::Ok(())
    };
    let (answer, test) = tokio::join!(dial, proxy);
    test?;
    assert!(answer.unwrap_err().to_string().contains("407"));
    phone.close().await?;
    Ok(())
}

#[tokio::test]
async fn registration_adapts_to_minimum_refreshes_and_unregisters() -> Result {
    let phone = SipVoiceBackend::new(options());
    phone.start().await?;
    let peer = Peer::new().await?;
    let password = Uuid::new_v4().to_string();
    let opts = RegisterOptions {
        domain: Some("localhost".into()),
        expires: 1,
    };
    let register = phone.register(peer.0.local_addr()?, "desk", &password, opts);
    let registrar = async {
        let (first, src) = peer.recv().await?;
        assert_eq!(first.method(), Some("REGISTER"));
        assert_eq!(first.first("expires"), Some("1"));
        peer.reply(&first, src, 423, ("Min-Expires", "2")).await?;
        let (second, _) = peer.recv().await?;
        assert_eq!(second.first("expires"), Some("2"));
        assert_eq!(second.sequence(), Some(2));
        let contact = format!(
            "{};expires=1",
            second.first("contact").ok_or("missing contact")?
        );
        peer.reply(&second, src, 200, ("Contact", &contact)).await?;
        Result::Ok(())
    };
    tokio::try_join!(register, registrar)?;
    let (refresh, src) = peer.recv().await?;
    assert_eq!(refresh.sequence(), Some(3));
    assert_eq!(refresh.first("expires"), Some("2"));
    peer.reply(&refresh, src, 200, ("Expires", "30")).await?;
    let unregister = async {
        let (last, _) = peer.recv().await?;
        assert_eq!(last.sequence(), Some(4));
        assert_eq!(last.first("expires"), Some("0"));
        peer.reply(&last, src, 200, ("Expires", "0")).await
    };
    tokio::try_join!(phone.close(), unregister)?;
    Ok(())
}

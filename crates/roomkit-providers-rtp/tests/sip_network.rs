//! Verify the advertised addresses on the wire against independent UDP endpoints.
#![cfg(feature = "sip")]

use aiosipua::{dialog::Dialog, headers::Via, sdp::SdpMessage, wire::Message};
use roomkit::{ChannelError, voice::VoiceBackend};
use roomkit_providers_rtp::sip::{
    DialOptions, RegisterOptions, SipVoiceBackend, SipVoiceBackendOptions,
};
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    time::Duration,
};
use tokio::{net::UdpSocket, time::timeout};
use uuid::Uuid;

type Result<T = ()> = std::result::Result<T, ChannelError>;
const LOCAL: Ipv4Addr = Ipv4Addr::LOCALHOST;
const PUBLIC: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 33);

async fn receive(peer: &UdpSocket) -> Result<(Message, SocketAddr)> {
    let mut data = vec![0; 65536];
    let (n, source) = timeout(Duration::from_secs(2), peer.recv_from(&mut data)).await??;
    Ok((
        Message::parse(data.get(..n).ok_or("short packet")?)?,
        source,
    ))
}

fn check_address(msg: &Message, user: &str, expected: SocketAddr) -> Result {
    let via = Via::parse(msg.first("via").ok_or("missing Via")?);
    assert_eq!(
        format!("{}:{}", via.host, via.port.ok_or("missing port")?),
        expected.to_string()
    );
    assert_eq!(
        msg.first("contact").ok_or("missing Contact")?,
        format!("<sip:{user}@{expected}>")
    );
    Ok(())
}

async fn reply(peer: &UdpSocket, request: &Message, src: SocketAddr, status: i64) -> Result {
    let dialog = Dialog::incoming(request, None, None, || "desk".into())?;
    let response = dialog.response(request, status, "", None);
    peer.send_to(&response.encode()?, src).await?;
    Ok(())
}

#[tokio::test]
async fn registration_and_invite_advertise_the_override_without_binding_it() -> Result {
    verify_override(LOCAL.into(), PUBLIC.into()).await
}

#[tokio::test]
async fn ipv6_contacts_use_brackets_and_sdp_uses_the_literal() -> Result {
    verify_override(Ipv6Addr::LOCALHOST.into(), "2001:db8::33".parse()?).await
}

async fn verify_override(local: IpAddr, public: IpAddr) -> Result {
    let peer = UdpSocket::bind((local, 0)).await?;
    let server = peer.local_addr()?;
    let phone = SipVoiceBackend::new(SipVoiceBackendOptions {
        local_sip_addr: (local, 0).into(),
        local_rtp_ip: local,
        advertised_ip: Some(public),
        ..Default::default()
    });
    let bound = phone.start().await?;
    let contact = SocketAddr::new(public, bound.port());
    let password = Uuid::new_v4().to_string();
    let registrar = async |expires: &str| -> Result {
        let (msg, src) = receive(&peer).await?;
        assert_eq!(bound, src);
        assert_eq!(msg.method(), Some("REGISTER"));
        assert_eq!(msg.first("expires"), Some(expires));
        check_address(&msg, "desk", contact)?;
        reply(&peer, &msg, src, 200).await
    };
    tokio::try_join!(
        phone.register(server, "desk", &password, RegisterOptions::default()),
        registrar("300")
    )?;
    let dial = phone.dial(
        "sip:600@localhost",
        "sip:desk@localhost",
        server,
        DialOptions {
            timeout: Duration::from_secs(2),
            ..Default::default()
        },
    );
    let inspect = async {
        let (invite, src) = receive(&peer).await?;
        assert_eq!(bound, src);
        assert_eq!(invite.method(), Some("INVITE"));
        check_address(&invite, "roomkit", contact)?;
        let sdp = SdpMessage::parse(std::str::from_utf8(&invite.body)?)?;
        assert_eq!(sdp.origin.network.address, public.to_string());
        assert_eq!(
            sdp.rtp_address("audio").ok_or("no audio")?.0,
            public.to_string()
        );
        reply(&peer, &invite, src, 486).await?;
        assert_eq!(receive(&peer).await?.0.method(), Some("ACK"));
        Result::Ok(())
    };
    let (outcome, checked) = tokio::join!(dial, inspect);
    checked?;
    assert!(matches!(outcome, Err(err) if err.to_string().contains("486")));
    tokio::try_join!(phone.close(), registrar("0"))?;
    Ok(())
}

#[tokio::test]
async fn rejects_unspecified_multicast_and_wrong_family_advertisements() -> Result {
    for advertised in ["0.0.0.0", "255.255.255.255", "224.0.0.1", "::1"] {
        let phone = SipVoiceBackend::new(SipVoiceBackendOptions {
            local_sip_addr: (LOCAL, 0).into(),
            advertised_ip: Some(advertised.parse()?),
            ..Default::default()
        });
        assert!(phone.start().await.is_err());
    }
    Ok(())
}

#[tokio::test]
async fn empty_peer_list_disallows_registration_and_dial_even_on_loopback() -> Result {
    let peer = UdpSocket::bind((LOCAL, 0)).await?;
    let server = peer.local_addr()?;
    let phone = SipVoiceBackend::new(SipVoiceBackendOptions {
        local_sip_addr: (LOCAL, 0).into(),
        trusted_peers: Some(vec![]),
        ..Default::default()
    });
    phone.start().await?;
    let password = Uuid::new_v4().to_string();
    let register = phone.register(server, "desk", &password, RegisterOptions::default());
    assert!(timeout(Duration::from_secs(1), register).await?.is_err());
    let dial = phone.dial(
        "sip:600@localhost",
        "sip:desk@localhost",
        server,
        DialOptions::default(),
    );
    assert!(timeout(Duration::from_secs(1), dial).await?.is_err());
    assert!(
        timeout(Duration::from_millis(100), peer.recv_from(&mut [0; 512]))
            .await
            .is_err()
    );
    phone.close().await
}

#[tokio::test]
async fn invalid_peer_and_relay_addresses_are_rejected_at_start() -> Result {
    for peer in [
        "127.0.0.1:0",
        "0.0.0.0:5060",
        "224.0.0.1:5060",
        "[::1]:5060",
    ] {
        let phone = SipVoiceBackend::new(SipVoiceBackendOptions {
            local_sip_addr: (LOCAL, 0).into(),
            trusted_peers: Some(vec![peer.parse()?]),
            ..Default::default()
        });
        assert!(phone.start().await.is_err());
    }
    for relay in ["0.0.0.0", "255.255.255.255", "224.0.0.1", "::1"] {
        let phone = SipVoiceBackend::new(SipVoiceBackendOptions {
            local_sip_addr: (LOCAL, 0).into(),
            trusted_media_ips: Some(vec![relay.parse()?]),
            ..Default::default()
        });
        assert!(phone.start().await.is_err());
    }
    Ok(())
}

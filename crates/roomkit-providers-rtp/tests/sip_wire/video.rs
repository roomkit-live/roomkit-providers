//! Offer audio and video from a separate SIP endpoint on loopback.
use super::{
    Codec, Dialog, HOST, LOCAL, OutgoingCall, Peer, Result, SdpMessage, Session,
    SipVoiceBackendOptions, WAIT,
};
use aiortp::rtp::Packet;
use aiosipua::sdp::Connection;
use roomkit::{
    video::{AudioVideoBackend, VideoOutput, VideoSessionState},
    voice::{VoiceAudio, VoiceBackend, VoiceSession},
};
use roomkit_providers_rtp::sip::{SipVideoBackend, SipVideoBackendOptions};
use std::sync::Arc;
use tokio::{net::UdpSocket, sync::mpsc, time::timeout};

fn desk() -> SipVideoBackend {
    SipVideoBackend::new(SipVideoBackendOptions {
        voice: SipVoiceBackendOptions {
            local_sip_addr: (LOCAL, 0).into(),
            ..Default::default()
        },
        ..Default::default()
    })
}

fn offer(audio: u16, video: u16, name: &str) -> SdpMessage {
    let session = Session::new(HOST, "91");
    let mut body = session.video_offer(video.into(), &Codec::new(111, name, 90000));
    body.media.extend(
        session
            .audio_offer(audio.into(), &Codec::new(0, "PCMU", 8000), 0, 20)
            .media,
    );
    body
}

fn invitation(peer: &Peer, body: &SdpMessage, id: &str) -> Result<OutgoingCall> {
    let dialog = Dialog::outgoing(id, "local", "sip:caller@localhost", "sip:desk@localhost");
    Ok(OutgoingCall::new(dialog, &peer.via(id), Some(body))?)
}

async fn establish(
    phone: &SipVideoBackend,
    peer: &Peer,
    body: &SdpMessage,
) -> Result<(Dialog, Arc<VoiceSession>, SdpMessage)> {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let off = phone.on_call(Arc::new(move |call| drop(tx.send(call))));
    let id = format!("video-{}", peer.port);
    let mut call = invitation(peer, body, &id)?;
    call.invite.set("X-Session-ID", &id);
    peer.send(&call.invite).await?;
    peer.response(100).await?;
    let reply = peer.response(200).await?;
    assert!(phone.video().get_session(&id).is_none());
    let (_, ack) = call.receive(&reply, &peer.via("ack"), false, None)?;
    peer.send(&ack.ok_or("no ACK")?).await?;
    let session = timeout(WAIT, rx.recv()).await?.ok_or("no voice")?;
    off();
    Ok((call.dialog, session, reply.sdp()?.ok_or("missing answer")?))
}

#[tokio::test]
async fn video_first_answer_binds_both_tracks_before_callbacks_and_ends_on_bye() -> Result {
    let phone = desk();
    assert_eq!(phone.name(), "SIP-AV");
    let peer = Peer::new(phone.start().await?).await?;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let video = phone.video();
    let view = Arc::clone(&video);
    let ready = tx.clone();
    let off = phone.on_session_ready(Arc::new(move |call| {
        assert!(view.get_session(&call.id).is_some());
        let _ = ready.send("audio");
    }));
    let ready = tx.clone();
    video.on_session_ready(Arc::new(move |_| {
        let _ = ready.send("video");
    }));
    video.on_client_disconnected(Arc::new(move |_| {
        let _ = tx.send("ended");
    }));
    let (mut dialog, call, answer) = establish(&phone, &peer, &offer(25000, 25002, "H264")).await?;
    assert_eq!(answer.media.len(), 2);
    assert_eq!(answer.media.first().ok_or("no video")?.media, "video");
    assert_ne!(answer.rtp_address("video"), answer.rtp_address("audio"));
    assert_eq!(timeout(WAIT, rx.recv()).await?, Some("audio"));
    assert_eq!(timeout(WAIT, rx.recv()).await?, Some("video"));
    assert_eq!(call.metadata.lock().unwrap()["has_video"], true);
    let track = video.for_call(&call)?.ok_or("no track")?;
    assert_eq!(track.metadata["video_codec"], "h264");
    assert_eq!(track.metadata["payload_type"], 111);
    peer.send(&dialog.hangup(&peer.via("bye"))?).await?;
    peer.response(200).await?;
    assert_eq!(timeout(WAIT, rx.recv()).await?, Some("ended"));
    assert_eq!(*track.state.borrow(), VideoSessionState::Ended);
    assert!(video.get_session(&call.id).is_none());
    off.ok_or("missing ready subscription")?();
    phone.close().await
}

#[tokio::test]
async fn unsupported_video_is_refused_without_losing_audio() -> Result {
    let phone = desk();
    let peer = Peer::new(phone.start().await?).await?;
    let (_, call, answer) = establish(&phone, &peer, &offer(25000, 25002, "AV1")).await?;
    assert_eq!(answer.rtp_address("video"), Some((HOST, 0)));
    assert!(answer.rtp_address("audio").is_some_and(|(_, p)| p > 0));
    assert!(phone.video().for_call(&call)?.is_none());
    assert_eq!(call.metadata.lock().unwrap()["has_video"], false);
    phone.close().await
}

async fn check_media(
    phone: &SipVideoBackend,
    call: &Arc<VoiceSession>,
    audio: &UdpSocket,
    peer: &UdpSocket,
) -> Result {
    let video = phone.video();
    let track = video.for_call(call)?.ok_or("no track")?;
    let mut buf = [0; 512];
    phone
        .send_audio(call, VoiceAudio::Bytes(vec![0; 320].into()))
        .await?;
    assert_eq!(timeout(WAIT, audio.recv(&mut buf)).await??, 172);
    video
        .send_video(&track, VideoOutput::Bytes(vec![0x65, 3].into()))
        .await?;
    let n = timeout(WAIT, peer.recv(&mut buf)).await??;
    let packet = Packet::parse(buf.get(..n).ok_or("no video")?)?;
    assert_eq!(packet.payload_type, 111);
    assert_eq!(packet.payload, [0x65, 3]);
    Ok(())
}

#[tokio::test]
async fn refresh_validates_both_destinations_before_switching_either_stream() -> Result {
    let phone = desk();
    let peer = Peer::new(phone.start().await?).await?;
    let audio = UdpSocket::bind((LOCAL, 0)).await?;
    let video = UdpSocket::bind((LOCAL, 0)).await?;
    let sdp = offer(
        audio.local_addr()?.port(),
        video.local_addr()?.port(),
        "H264",
    );
    let (mut dialog, call, initial) = establish(&phone, &peer, &sdp).await?;
    check_media(&phone, &call, &audio, &video).await?;
    let new_audio = UdpSocket::bind((LOCAL, 0)).await?;
    let new_video = UdpSocket::bind((LOCAL, 0)).await?;
    let change = offer(
        new_audio.local_addr()?.port(),
        new_video.local_addr()?.port(),
        "H264",
    );
    let mut invalid = change.clone();
    invalid.media.first_mut().ok_or("no video")?.connection = Some(Connection::new("192.0.2.1"));
    let mut request = dialog.request("INVITE", &peer.via("invalid"))?;
    request.set_sdp(&invalid);
    peer.send(&request).await?;
    peer.response(488).await?;
    check_media(&phone, &call, &audio, &video).await?;
    let mut request = dialog.request("INVITE", &peer.via("valid"))?;
    request.set_sdp(&change);
    peer.send(&request).await?;
    let answer = peer.response(200).await?.sdp()?.ok_or("missing SDP")?;
    assert_eq!(answer.rtp_address("video"), initial.rtp_address("video"));
    peer.send(&dialog.ack(&peer.via("refresh-ack"), dialog.local_cseq))
        .await?;
    check_media(&phone, &call, &new_audio, &new_video).await?;
    phone.close().await
}

#[tokio::test]
async fn one_port_pair_refuses_video_but_remains_available_for_voice() -> Result {
    let mut range = None;
    for _ in 0..64 {
        let rtp = UdpSocket::bind((LOCAL, 0)).await?;
        let port = rtp.local_addr()?.port();
        if port.is_multiple_of(2)
            && port < 65534
            && UdpSocket::bind((LOCAL, port + 1)).await.is_ok()
        {
            range = Some(port);
            break;
        }
    }
    let port = range.ok_or("no free pair")?;
    let phone = SipVideoBackend::new(SipVideoBackendOptions {
        voice: SipVoiceBackendOptions {
            local_sip_addr: (LOCAL, 0).into(),
            rtp_port_start: port,
            rtp_port_end: port + 2,
            ..Default::default()
        },
        ..Default::default()
    });
    let peer = Peer::new(phone.start().await?).await?;
    let rejected = invitation(&peer, &offer(25000, 25002, "H264"), "too-many-ports")?;
    peer.send(&rejected.invite).await?;
    peer.response(503).await?;
    let body = Session::new(HOST, "12").audio_offer(25000, &Codec::new(0, "PCMU", 8000), 0, 20);
    let (_, call, answer) = establish(&phone, &peer, &body).await?;
    assert_eq!(answer.rtp_address("audio"), Some((HOST, port.into())));
    assert!(answer.media("video").is_none());
    assert!(phone.video().for_call(&call)?.is_none());
    phone.close().await?;
    let _reused = UdpSocket::bind((LOCAL, port)).await?;
    Ok(())
}

#[tokio::test]
async fn video_offers_require_the_same_inbound_authentication_as_voice() -> Result {
    let phone = SipVideoBackend::new(SipVideoBackendOptions {
        voice: SipVoiceBackendOptions {
            local_sip_addr: (LOCAL, 0).into(),
            auth_users: [("caller".to_owned(), uuid::Uuid::new_v4().to_string())].into(),
            ..Default::default()
        },
        ..Default::default()
    });
    let peer = Peer::new(phone.start().await?).await?;
    let unauthenticated = invitation(&peer, &offer(25000, 25002, "H264"), "challenge")?;
    peer.send(&unauthenticated.invite).await?;
    peer.response(401).await?;
    assert!(phone.get_session("challenge").is_none());
    assert!(phone.video().get_session("challenge").is_none());
    phone.close().await
}

#[tokio::test]
async fn explicit_vp8_and_vp9_negotiate_and_reassemble_complete_frames() -> Result {
    use roomkit::video::{VideoFrame, VideoFrameOptions};
    for codec in ["vp8", "vp9"] {
        let phone = SipVideoBackend::new(SipVideoBackendOptions {
            voice: SipVoiceBackendOptions {
                local_sip_addr: (LOCAL, 0).into(),
                ..Default::default()
            },
            supported_video_codecs: vec![codec.to_uppercase()],
        });
        let peer = Peer::new(phone.start().await?).await?;
        let remote = UdpSocket::bind((LOCAL, 0)).await?;
        let video = phone.video();
        let (tx, mut frames) = mpsc::unbounded_channel();
        video.add_video_tap(Arc::new(move |_, frame| drop(tx.send(frame))));
        let body = offer(25000, remote.local_addr()?.port(), codec);
        let (_, call, _) = establish(&phone, &peer, &body).await?;
        let track = video.for_call(&call)?.ok_or("missing VP track")?;
        let data = vec![0x20; 3500];
        let frame = VideoFrame::new(
            data.clone().into(),
            VideoFrameOptions {
                codec: codec.into(),
                keyframe: true,
                ..Default::default()
            },
        )?;
        Arc::clone(&video).send_video_sync(track, frame);
        loop {
            let mut buf = [0; 1600];
            let (n, source) = timeout(WAIT, remote.recv_from(&mut buf)).await??;
            let bytes = buf.get(..n).ok_or("bad packet")?;
            remote.send_to(bytes, source).await?;
            if Packet::parse(bytes)?.marker {
                break;
            }
        }
        let picture = timeout(WAIT, frames.recv())
            .await?
            .ok_or("missing VP frame")?;
        assert_eq!(picture.codec, codec);
        assert_eq!(picture.data, data);
        assert!(picture.keyframe);
        phone.close().await?;
    }
    Ok(())
}

#[tokio::test]
async fn roomkit_bridges_video_between_two_admitted_sip_calls() -> Result {
    use roomkit::{
        AttachChannelOptions, AudioVideoChannel, AudioVideoChannelOptions, Channel,
        CreateRoomOptions, RoomKit, RoomKitOptions, framework_aware, video::VideoBridgeConfig,
        voice::JoinOptions,
    };
    let phone = Arc::new(desk());
    let addr = phone.start().await?;
    let kit = RoomKit::new(RoomKitOptions::default());
    let channel = AudioVideoChannel::new(
        "av".try_into()?,
        Arc::<SipVideoBackend>::clone(&phone),
        AudioVideoChannelOptions {
            video_bridge: Some(VideoBridgeConfig::default()),
            ..Default::default()
        },
    )?;
    let id = channel.channel_id();
    kit.register_channel(framework_aware(channel))?;
    let room = kit.create_room(CreateRoomOptions::default()).await?;
    kit.attach_channel(&room.id, &id, AttachChannelOptions::default())
        .await?;
    let a = Peer::new(addr).await?;
    let b = Peer::new(addr).await?;
    let sender = UdpSocket::bind((LOCAL, 0)).await?;
    let receiver = UdpSocket::bind((LOCAL, 0)).await?;
    let (_, alice, answer) = establish(
        &phone,
        &a,
        &offer(23000, sender.local_addr()?.port(), "H264"),
    )
    .await?;
    let (_, bob, _) = establish(
        &phone,
        &b,
        &offer(23002, receiver.local_addr()?.port(), "H264"),
    )
    .await?;
    for call in [&alice, &bob] {
        kit.join(
            &room.id,
            &id,
            JoinOptions {
                session: Some(Arc::clone(call)),
                ..Default::default()
            },
        )
        .await?;
    }
    let (_, port) = answer.rtp_address("video").ok_or("missing video port")?;
    let packet = Packet {
        payload_type: 111,
        timestamp: 4500,
        sequence: 17,
        ssrc: 51,
        marker: true,
        payload: vec![0x65, 7, 42],
        ..Default::default()
    };
    sender
        .send_to(&packet.encode()?, (LOCAL, u16::try_from(port)?))
        .await?;
    let mut buf = [0; 128];
    let n = timeout(WAIT, receiver.recv(&mut buf)).await??;
    let relayed = Packet::parse(buf.get(..n).ok_or("truncated packet")?)?;
    assert_eq!(relayed.payload, packet.payload);
    assert_eq!(relayed.timestamp, packet.timestamp);
    kit.leave(&alice).await?;
    assert!(phone.video().get_session(&alice.id).is_none());
    assert!(phone.video().get_session(&bob.id).is_some());
    kit.leave(&bob).await?;
    kit.close().await?;
    phone.close().await
}

#[tokio::test]
async fn filter_refuses_before_publication_and_errors_fail_closed() -> Result {
    let desk = desk();
    let peer = Peer::new(desk.start().await?).await?;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let _observe = desk.on_call(Arc::new(move |s| drop(tx.send(s))));
    desk.set_invite_filter(Some(Arc::new(|_, bytes| {
        Box::pin(async move {
            assert!(
                !String::from_utf8_lossy(&bytes)
                    .to_lowercase()
                    .contains("authorization:")
            );
            tokio::task::yield_now().await;
            Ok(Some((403, "Not provisioned".into())))
        })
    })));
    let mut rejected = invitation(&peer, &offer(25000, 25002, "H264"), "reject")?;
    rejected.invite.set("Proxy-Authorization", "redacted");
    peer.send(&rejected.invite).await?;
    peer.response(100).await?;
    peer.response(403).await?;
    desk.set_invite_filter(Some(Arc::new(|_, _| {
        Box::pin(async { Err("lookup unavailable".into()) })
    })));
    let failed = invitation(&peer, &offer(25000, 25002, "H264"), "failed")?;
    peer.send(&failed.invite).await?;
    peer.response(100).await?;
    peer.response(500).await?;
    assert!(calls.try_recv().is_err());
    desk.close().await
}

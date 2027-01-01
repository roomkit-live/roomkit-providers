//! Verify signaling, session identity and media over real loopback sockets.
#![cfg(feature = "sip")]
use roomkit::{
    ChannelError,
    model::{ChannelId, Metadata, ParticipantId, RoomId},
    voice::{SendDtmfOptions, VoiceAudio, VoiceBackend, VoiceSession, VoiceSessionState},
};
use roomkit_providers_rtp::sip::{DialOptions, SipVoiceBackend, SipVoiceBackendOptions};
use serde_json::json;
use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};
use tokio::{net::UdpSocket, sync::mpsc, time::timeout};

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

fn request(pt: u8) -> DialOptions {
    DialOptions {
        codec: pt,
        timeout: WAIT,
        extra_headers: vec![
            ("X-Room-ID".into(), "meeting".into()),
            ("X-Session-ID".into(), "extension".into()),
        ],
        ..Default::default()
    }
}

fn arrivals(backend: &SipVoiceBackend) -> mpsc::UnboundedReceiver<Arc<VoiceSession>> {
    let (tx, rx) = mpsc::unbounded_channel();
    drop(backend.on_call(Arc::new(move |session| drop(tx.send(session)))));
    rx
}

async fn media(
    sender: &SipVoiceBackend,
    out: &VoiceSession,
    receiver: &SipVoiceBackend,
    incoming: &VoiceSession,
    pt: u8,
) -> Result {
    let rate = if pt == 9 { 16_000 } else { 8000 };
    {
        let meta = incoming
            .metadata
            .lock()
            .map_err(|_| "metadata lock poisoned")?;
        for key in [
            "codec_sample_rate",
            "input_sample_rate",
            "output_sample_rate",
        ] {
            assert_eq!(meta.get(key), Some(&json!(rate)));
        }
    }
    let (tx, mut frames) = mpsc::unbounded_channel();
    let off = receiver
        .on_audio_received(Arc::new(move |s, pcm| {
            let result = tx.send((s, pcm));
            Box::pin(async move {
                result?;
                Ok(())
            })
        }))
        .ok_or("missing callback support")?;
    let (tx, mut keys) = mpsc::unbounded_channel();
    let stop = receiver
        .on_dtmf_received(Arc::new(move |_, digit| drop(tx.send(digit))))
        .ok_or("missing callback support")?;
    sender
        .send_audio(
            out,
            VoiceAudio::Bytes(1000_i16.to_le_bytes().repeat(rate * 3 / 50).into()),
        )
        .await?;
    let (target, frame) = timeout(WAIT, frames.recv()).await?.ok_or("missing PCM")?;
    assert!(std::ptr::eq(target.as_ref(), incoming));
    assert_eq!(frame.len(), rate / 25);
    // G.722 needs a few samples to converge at the start of the stream.
    let sample = i16::from_le_bytes(*frame.as_chunks::<2>().0.last().ok_or("truncated sample")?);
    assert!((950..=1050).contains(&sample));
    for digit in "11#".chars() {
        sender.send_dtmf(out, digit, SendDtmfOptions::default())?;
        let event = timeout(WAIT, keys.recv()).await?.ok_or("missing DTMF")?;
        assert_eq!(event.digit, digit.to_string());
        assert!((event.duration_ms - 160.).abs() < 0.001);
    }
    stop();
    off();
    Ok(())
}

#[tokio::test]
async fn media_both_directions_with_dynamic_digits_and_reused_extension() -> Result {
    let caller = SipVoiceBackend::new(SipVoiceBackendOptions {
        dtmf_payload_type: 110,
        ..options()
    });
    let desk = SipVoiceBackend::new(options());
    let addr = desk.start().await?;
    assert_eq!(desk.start().await?, addr);
    caller.start().await?;
    let mut calls = arrivals(&desk);
    let (tx, mut ended) = mpsc::unbounded_channel();
    let off = desk
        .on_client_disconnected(Arc::new(move |s| drop(tx.send(s))))
        .ok_or("missing callback support")?;
    let mut previous: Option<Arc<VoiceSession>> = None;
    for pt in [9, 0, 8] {
        let out = caller.dial(TO, FROM, addr, request(pt)).await?;
        let inc = timeout(WAIT, calls.recv()).await?.ok_or("missing call")?;
        assert_eq!(inc.id, "extension");
        assert_eq!(inc.room_id.as_str(), "meeting");
        assert_eq!(inc.metadata.lock().unwrap()["caller_user"], "caller");
        assert_eq!(inc.metadata.lock().unwrap()["payload_type"], pt);
        let binding = desk
            .connect(
                &RoomId::new("meeting")?,
                &ParticipantId::new("user")?,
                &ChannelId::new("voice")?,
                Some(Metadata::from_iter([("session_id".into(), json!(inc.id))])),
            )
            .await?;
        assert!(Arc::ptr_eq(&binding, &inc));
        if let Some(old) = previous.take() {
            desk.disconnect(&old).await?;
            assert!(
                desk.send_dtmf(&old, '2', SendDtmfOptions::default())
                    .is_err()
            );
        }
        let error = caller.dial(TO, FROM, addr, request(pt)).await.unwrap_err();
        assert!(error.to_string().contains("486"));
        assert!(calls.is_empty());
        media(&caller, &out, &desk, &inc, pt).await?;
        media(&desk, &inc, &caller, &out, pt).await?;
        caller.disconnect(&out).await?;
        let closed = timeout(WAIT, ended.recv()).await?.ok_or("missing hangup")?;
        assert!(Arc::ptr_eq(&inc, &closed));
        assert_eq!(closed.state(), VoiceSessionState::Ended);
        assert!(desk.get_session("extension").is_none());
        previous = Some(inc);
    }
    off();
    desk.close().await?;
    caller.close().await?;
    Ok(())
}

#[tokio::test]
async fn rejection_and_capacity_release() -> Result {
    let caller = SipVoiceBackend::new(options());
    let desk = SipVoiceBackend::new(SipVoiceBackendOptions {
        max_sessions: 1,
        supported_codecs: vec![8],
        ..options()
    });
    let addr = desk.start().await?;
    caller.start().await?;
    let mut calls = arrivals(&desk);
    let error = caller.dial(TO, FROM, addr, request(0)).await.unwrap_err();
    assert!(error.to_string().contains("488"));
    let first = caller.dial(TO, FROM, addr, request(8)).await?;
    let inc = timeout(WAIT, calls.recv()).await?.ok_or("missing call")?;
    let error = caller.dial(TO, FROM, addr, request(8)).await.unwrap_err();
    assert!(error.to_string().contains("503"));
    let (tx, mut ended) = mpsc::unbounded_channel();
    let off = caller.on_call_disconnected(Arc::new(move |s| drop(tx.send(s))));
    desk.disconnect(&inc).await?;
    assert!(Arc::ptr_eq(
        &first,
        &timeout(WAIT, ended.recv()).await?.unwrap()
    ));
    let second = caller.dial(TO, FROM, addr, request(8)).await?;
    timeout(WAIT, calls.recv())
        .await?
        .ok_or("missing second call")?;
    desk.close().await?;
    desk.close().await?;
    assert!(Arc::ptr_eq(
        &second,
        &timeout(WAIT, ended.recv()).await?.unwrap()
    ));
    caller.close().await?;
    off();
    Ok(())
}

async fn receive(peer: &UdpSocket) -> Result<(aiosipua::wire::Message, SocketAddr)> {
    let mut buf = vec![0; 65536];
    let (size, addr) = timeout(WAIT, peer.recv_from(&mut buf)).await??;
    Ok((
        aiosipua::wire::Message::parse(buf.get(..size).ok_or("truncated datagram")?)?,
        addr,
    ))
}

#[tokio::test]
async fn dial_timeout_cancels_invitation_and_frees_reserved_pair() -> Result {
    let phone = SipVoiceBackend::new(SipVoiceBackendOptions {
        rtp_port_start: 22000,
        rtp_port_end: 23000,
        ..options()
    });
    phone.start().await?;
    let peer = UdpSocket::bind((LOCAL, 0)).await?;
    let dial = phone.dial(
        TO,
        FROM,
        peer.local_addr()?,
        DialOptions {
            timeout: Duration::from_millis(180),
            ..request(0)
        },
    );
    let remote = async {
        let (invite, _) = receive(&peer).await?;
        assert_eq!(invite.method(), Some("INVITE"));
        let sdp = invite.sdp()?.ok_or("no offer")?;
        let port = u16::try_from(sdp.rtp_address("audio").ok_or("no port")?.1)?;
        for p in [port, port + 1] {
            assert!(UdpSocket::bind((LOCAL, p)).await.is_err());
        }
        let (cancel, _) = receive(&peer).await?;
        assert_eq!(cancel.method(), Some("CANCEL"));
        assert_eq!(cancel.first("call-id"), invite.first("call-id"));
        Result::Ok(port)
    };
    let (result, remote) = tokio::join!(dial, remote);
    let port = remote?;
    assert!(result.unwrap_err().to_string().contains("timed out"));
    let _rtp = UdpSocket::bind((LOCAL, port)).await?;
    let _control = UdpSocket::bind((LOCAL, port + 1)).await?;
    phone.close().await?;
    Ok(())
}

#[tokio::test]
async fn dropping_a_dial_releases_media_and_ends_a_late_answer() -> Result {
    use aiosipua::{
        call::IncomingCall,
        sdp::{Audio, Session},
    };
    let phone = SipVoiceBackend::new(options());
    let local = phone.start().await?;
    let peer = UdpSocket::bind((LOCAL, 0)).await?;
    let addr = peer.local_addr()?;
    let invite = {
        let dial = phone.dial(TO, FROM, addr, request(0));
        tokio::select! {
            result=dial=>return Err(format!("early response {result:?}").into()),
            result=receive(&peer)=>result?.0,
        }
    };
    let mut call = IncomingCall::new(invite, "late")?;
    let (cancel, _) = receive(&peer).await?;
    assert_eq!(cancel.method(), Some("CANCEL"));
    let offer = call.offer.as_ref().ok_or("missing offer")?;
    let sdp = Session::new("127.0.0.1", "101").negotiate(offer, Some(&Audio::new(27000)), None)?;
    let ok = call.accept(Some(&sdp.answer))?;
    peer.send_to(&ok.encode()?, local).await?;
    let (ack, _) = receive(&peer).await?;
    assert!(call.matches_ack(&ack));
    let (bye, _) = receive(&peer).await?;
    assert_eq!(bye.method(), Some("BYE"));
    call.dialog
        .validate(&bye)
        .map_err(|n| format!("unexpected BYE {n}"))?;
    assert!(phone.get_session(&call.dialog.call_id).is_none());
    phone.close().await?;
    Ok(())
}

#[tokio::test]
async fn routing_precedes_readiness_and_watchdog_reports_missing_or_lost_rtp() -> Result {
    let phone = SipVoiceBackend::new(options());
    phone.start().await?;
    let desk = SipVoiceBackend::new(SipVoiceBackendOptions {
        rtp_establishment_timeout: Duration::from_millis(250),
        rtp_inactivity_timeout: Duration::from_millis(150),
        ..options()
    });
    let addr = desk.start().await?;
    let mut sessions = arrivals(&desk);
    let (tx, mut ends) = mpsc::unbounded_channel();
    let stop = desk.on_call_disconnected(Arc::new(move |s| drop(tx.send(s))));
    let (tx, mut events) = mpsc::unbounded_channel();
    let notify = tx.clone();
    let off = phone.on_call(Arc::new(move |s| drop(notify.send(("route", s)))));
    let ready = phone
        .on_session_ready(Arc::new(move |s| drop(tx.send(("ready", s)))))
        .ok_or("missing ready callback")?;
    for reason in ["media_not_established", "media_lost"] {
        let out = phone.dial(TO, FROM, addr, request(8)).await?;
        let session = timeout(WAIT, sessions.recv())
            .await?
            .ok_or("missing call")?;
        for expected in ["route", "ready"] {
            let (label, call) = events.try_recv()?;
            assert_eq!(label, expected);
            assert!(Arc::ptr_eq(&call, &out));
        }
        if reason == "media_lost" {
            phone
                .send_audio(&out, VoiceAudio::Bytes(vec![0; 960].into()))
                .await?;
        }
        let closed = timeout(WAIT, ends.recv())
            .await?
            .ok_or("missing media timeout")?;
        assert!(Arc::ptr_eq(&session, &closed));
        assert_eq!(closed.metadata.lock().unwrap()["disconnect_reason"], reason);
        assert_eq!(closed.state(), VoiceSessionState::Ended);
        assert!(ends.is_empty());
    }
    stop();
    off();
    ready();
    phone.close().await?;
    desk.close().await?;
    Ok(())
}

#[tokio::test]
async fn cancelled_close_drains_previous_sessions_before_restart() -> Result {
    let phone = SipVoiceBackend::new(options());
    let desk = SipVoiceBackend::new(options());
    phone.start().await?;
    let mut calls = arrivals(&desk);
    let addr = desk.start().await?;
    let out = phone.dial(TO, FROM, addr, request(0)).await?;
    let first = timeout(WAIT, calls.recv())
        .await?
        .ok_or("missing first call")?;
    let mut close = desk.close();
    assert!(futures_util::poll!(&mut close).is_pending());
    drop(close);
    let addr = desk.start().await?;
    assert_eq!(first.state(), VoiceSessionState::Ended);
    let new = phone.dial(TO, FROM, addr, request(0)).await?;
    let second = timeout(WAIT, calls.recv())
        .await?
        .ok_or("missing second call")?;
    assert_eq!(second.state(), VoiceSessionState::Active);
    assert_ne!(out.id, new.id);
    desk.close().await?;
    phone.close().await?;
    Ok(())
}

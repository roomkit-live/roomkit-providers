//! Exercise the public voice contract on loopback with an independent UDP socket.
use aiortp::{
    rtcp::{Block, report::Report},
    rtp::Packet,
};
use bytes::Bytes;
use futures_util::stream;
use roomkit::{
    ChannelError,
    model::{ChannelId, Metadata, ParticipantId, RoomId},
    voice::{
        AudioChunk, SendDtmfOptions, VoiceAudio, VoiceBackend, VoiceCapability, VoiceSession,
        VoiceSessionState,
    },
};
use roomkit_providers_rtp::{PortAllocator, RtpVoiceBackend, RtpVoiceBackendOptions};
use serde_json::json;
use std::{net::Ipv4Addr, sync::Arc, time::Duration};
use tokio::{net::UdpSocket, sync::mpsc, time::timeout};

const HOST: &str = "127.0.0.1";
const WAIT: Duration = Duration::from_secs(2);
type Result<T = ()> = std::result::Result<T, ChannelError>;

async fn pair() -> Result<(UdpSocket, UdpSocket)> {
    for _ in 0..100 {
        let a = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let port = a.local_addr()?.port();
        if port.is_multiple_of(2)
            && let Ok(b) = UdpSocket::bind((Ipv4Addr::LOCALHOST, port + 1)).await
        {
            return Ok((a, b));
        }
    }
    Err("no adjacent loopback port pair".into())
}

async fn connect(backend: &RtpVoiceBackend, remote: u16) -> Result<Arc<VoiceSession>> {
    let mut meta = Metadata::new();
    meta.insert("remote_addr".into(), json!([HOST, remote]));
    meta.insert("label".into(), json!("participant"));
    backend
        .connect(
            &RoomId::new("room")?,
            &ParticipantId::new("a")?,
            &ChannelId::new("voice")?,
            Some(meta),
        )
        .await
}

async fn recv(peer: &UdpSocket) -> Result<Packet> {
    let mut bytes = [0; 2048];
    let n = timeout(WAIT, peer.recv(&mut bytes)).await??;
    Ok(Packet::parse(bytes.get(..n).ok_or("invalid size")?)?)
}

fn options(payload_type: u8) -> RtpVoiceBackendOptions {
    RtpVoiceBackendOptions {
        local_addr: (HOST.into(), 0),
        payload_type,
        ..Default::default()
    }
}

#[tokio::test]
async fn codecs_and_clock_on_the_wire() -> Result {
    for (pt, sample) in [
        (8, vec![0xfa, 0x7a]),
        (0, vec![0xce, 0x4e]),
        (11, vec![3, 232, 252, 24]),
    ] {
        let (peer, _control) = pair().await?;
        let backend = Arc::new(RtpVoiceBackend::new(options(pt)));
        let call = connect(&backend, peer.local_addr()?.port()).await?;
        let pcm = [232, 3, 24, 252];
        backend
            .send_audio(&call, VoiceAudio::Bytes(pcm.repeat(160).into()))
            .await?;
        let first = recv(&peer).await?;
        let next = recv(&peer).await?;
        assert_eq!(first.payload_type, pt);
        assert_eq!(first.payload, sample.repeat(80));
        assert_eq!(next.timestamp, first.timestamp.wrapping_add(160));
        assert_eq!(next.sequence, first.sequence.wrapping_add(1));
        assert_eq!(next.ssrc, first.ssrc);
        Arc::clone(&backend)
            .send_audio_sync(Arc::clone(&call), AudioChunk::new(pcm.to_vec().into()))?;
        assert_eq!(recv(&peer).await?.payload, sample);
        backend.disconnect(&call).await?;
    }
    Ok(())
}

#[tokio::test]
async fn g722_uses_two_pcm_samples_per_tick_and_keeps_history_across_packets() -> Result {
    let (peer, _control) = pair().await?;
    let backend = RtpVoiceBackend::new(options(9));
    let call = connect(&backend, peer.local_addr()?.port()).await?;
    assert_eq!(call.metadata.lock().unwrap()["clock_rate"], 8000);
    assert_eq!(call.metadata.lock().unwrap()["codec_sample_rate"], 16_000);
    let pcm = 1000_i16.to_le_bytes().repeat(640);
    backend
        .send_audio(&call, VoiceAudio::Bytes(pcm.into()))
        .await?;
    let a = recv(&peer).await?;
    let b = recv(&peer).await?;
    assert_eq!((a.payload_type, b.payload_type), (9, 9));
    assert_eq!((a.payload.len(), b.payload.len()), (160, 160));
    assert_eq!(b.timestamp, a.timestamp.wrapping_add(160));
    // FFmpeg G.722 reference for consecutive 20 ms packets of constant PCM.
    assert!(a.payload.starts_with(&[222, 52, 148, 34, 137, 32, 160, 36]));
    assert!(
        b.payload
            .starts_with(&[250, 247, 255, 241, 248, 248, 245, 250])
    );
    backend.disconnect(&call).await?;
    Ok(())
}

#[tokio::test]
async fn g722_short_packets_advance_by_the_audio_sent() -> Result {
    let (peer, _control) = pair().await?;
    let backend = RtpVoiceBackend::new(options(9));
    let call = connect(&backend, peer.local_addr()?.port()).await?;
    let send = |data| backend.send_audio(&call, VoiceAudio::Bytes(data));
    assert!(send(Bytes::from_static(&[0])).await.is_err());
    send(Bytes::from(vec![0; 320])).await?;
    send(Bytes::from_static(&[0, 0])).await?;
    send(Bytes::from(vec![0; 640])).await?;
    let first = recv(&peer).await?;
    let tail = recv(&peer).await?;
    let next = recv(&peer).await?;
    assert_eq!(first.payload.len(), 80);
    assert_eq!(tail.payload.len(), 1);
    assert_eq!(tail.timestamp, first.timestamp.wrapping_add(80));
    assert_eq!(next.timestamp, tail.timestamp.wrapping_add(1));
    backend.close().await?;
    Ok(())
}

#[tokio::test]
async fn stream_splits_pcm_pads_tail_and_cancels_pending_read() -> Result {
    let (peer, _control) = pair().await?;
    let backend = RtpVoiceBackend::new(options(8));
    let call = connect(&backend, peer.local_addr()?.port()).await?;
    let chunks = stream::iter([
        Ok(AudioChunk::new(Bytes::from_static(&[232]))),
        Ok(AudioChunk::new(Bytes::from_static(&[3]))),
    ]);
    backend
        .send_audio(&call, VoiceAudio::Stream(Box::pin(chunks)))
        .await?;
    let packet = recv(&peer).await?;
    assert_eq!(packet.payload.len(), 160);
    assert_eq!(packet.payload[0], 0xfa);
    assert_eq!(packet.payload[1..], [0xd5; 159]);
    let mut playing = backend.send_audio(&call, VoiceAudio::Stream(Box::pin(stream::pending())));
    tokio::select! {
        biased;
        value=&mut playing => return Err(format!("stream stopped early {value:?}").into()),
        ()=tokio::task::yield_now()=>{}
    }
    assert!(backend.is_playing(&call));
    assert!(backend.cancel_audio(&call).await?);
    timeout(WAIT, playing).await??;
    assert!(!backend.is_playing(&call));
    assert!(!backend.cancel_audio(&call).await?);
    backend.close().await?;
    Ok(())
}

#[tokio::test]
async fn inbound_network_samples_and_control_reports() -> Result {
    let (peer, control) = pair().await?;
    let backend = RtpVoiceBackend::new(RtpVoiceBackendOptions {
        rtcp_interval: 0.03,
        ..options(8)
    });
    let (tx, mut rx) = mpsc::unbounded_channel();
    let off = backend
        .on_audio_received(Arc::new(move |session, pcm| {
            let sent = tx.send((session.id.clone(), pcm));
            Box::pin(async move {
                sent?;
                Ok(())
            })
        }))
        .unwrap();
    let call = connect(&backend, peer.local_addr()?.port()).await?;
    backend
        .send_audio(&call, VoiceAudio::Bytes(vec![0; 320].into()))
        .await?;
    let (_, source) = timeout(WAIT, peer.recv_from(&mut [0; 512])).await??;
    peer.send_to(&[0; 3], source).await?;
    for seq in 0u16..10 {
        let packet = Packet {
            ssrc: 10,
            payload_type: 8,
            sequence: 65533u16.wrapping_add(seq),
            timestamp: u32::from(seq) * 160,
            payload: [0xfa, 0x7a].repeat(80),
            ..Packet::default()
        };
        peer.send_to(&packet.encode()?, source).await?;
    }
    let (session, frame) = timeout(WAIT, rx.recv()).await?.unwrap();
    assert_eq!(session, call.id);
    assert_eq!(frame, [240, 3, 16, 252].repeat(80));
    let mut buf = [0u8; 2048];
    timeout(WAIT, async {
        loop {
            let n = control.recv(&mut buf).await?;
            let compound = Block::parse_compound(&buf[..n])?;
            assert_eq!(compound[1].kind, 202);
            let report = Report::parse(&compound[0])?;
            assert_eq!(report.sender.unwrap().packet_count, 1);
            if let Some(rr) = report.reports.first() {
                assert_eq!(rr.ssrc, 10);
                return Result::Ok(());
            }
        }
    })
    .await??;
    off();
    backend.close().await?;
    Ok(())
}

#[tokio::test]
async fn registered_sessions_repeated_keys_and_port_release() -> Result {
    let (a, b) = pair().await?;
    let (c, d) = pair().await?;
    let port = a.local_addr()?.port();
    let other = c.local_addr()?.port();
    drop((a, b, c, d));
    let caller = RtpVoiceBackend::new(RtpVoiceBackendOptions {
        port_allocator: Some(PortAllocator {
            port_range: (port, port + 1),
        }),
        ..options(0)
    });
    let receiver = RtpVoiceBackend::new(RtpVoiceBackendOptions {
        local_addr: (HOST.into(), other),
        ..options(0)
    });
    let (keys, mut digits) = mpsc::unbounded_channel();
    let off = receiver
        .on_dtmf_received(Arc::new(move |session, event| {
            keys.send((session.id.clone(), event.digit, event.duration_ms))
                .unwrap();
        }))
        .unwrap();
    let (ready, mut sessions) = mpsc::unbounded_channel();
    let stop = receiver
        .on_session_ready(Arc::new(move |session| ready.send(session).unwrap()))
        .unwrap();
    let incoming = connect(&receiver, port).await?;
    assert!(Arc::ptr_eq(&sessions.try_recv()?, &incoming));
    assert_eq!(incoming.state(), VoiceSessionState::Active);
    assert_eq!(incoming.metadata.lock().unwrap()["label"], "participant");
    let outgoing = connect(&caller, other).await?;
    assert!(connect(&caller, other).await.is_err());
    assert_eq!(caller.name(), "RTP");
    assert_eq!(
        caller.capabilities(),
        VoiceCapability::DTMF_SIGNALING | VoiceCapability::INTERRUPTION
    );
    for digit in "11#".chars() {
        caller.send_dtmf(&outgoing, digit, SendDtmfOptions::default())?;
        let (id, got, ms) = timeout(WAIT, digits.recv()).await?.unwrap();
        assert_eq!((id, got), (incoming.id.clone(), digit.to_string()));
        assert!((ms - 160.0).abs() < 0.001);
    }
    assert!(digits.is_empty());
    assert_eq!(caller.list_sessions(&outgoing.room_id).len(), 1);
    assert_eq!(caller.list_sessions(&RoomId::new("other")?), Vec::new());
    caller.disconnect(&outgoing).await?;
    assert!(caller.get_session(&outgoing.id).is_none());
    assert_eq!(outgoing.state(), VoiceSessionState::Ended);
    let _media = UdpSocket::bind((HOST, port)).await?;
    let _control = UdpSocket::bind((HOST, port + 1)).await?;
    stop();
    off();
    receiver.close().await?;
    assert_eq!(incoming.state(), VoiceSessionState::Ended);
    Ok(())
}

#[tokio::test]
async fn close_sends_one_bye_for_each_session() -> Result {
    let (peer, control) = pair().await?;
    let backend = RtpVoiceBackend::new(RtpVoiceBackendOptions {
        remote_addr: Some((HOST.into(), peer.local_addr()?.port())),
        ..options(0)
    });
    let mut sessions = Vec::new();
    for id in ["one", "two"] {
        let call = backend
            .connect(
                &RoomId::new(id)?,
                &ParticipantId::new("caller")?,
                &ChannelId::new("voice")?,
                None,
            )
            .await?;
        backend
            .send_audio(&call, VoiceAudio::Bytes(vec![0; 320].into()))
            .await?;
        sessions.push((call, recv(&peer).await?.ssrc));
    }
    backend.close().await?;
    backend.close().await?;
    let mut ended = Vec::new();
    for _ in 0..sessions.len() {
        let mut buf = [0; 128];
        let n = timeout(WAIT, control.recv(&mut buf)).await??;
        let packets = Block::parse_compound(&buf[..n])?;
        assert_eq!(packets.len(), 1);
        assert_eq!(packets[0].kind, 203);
        assert_eq!(packets[0].count, 1);
        ended.push(packets[0].payload.clone());
    }
    for (call, ssrc) in sessions {
        assert!(ended.contains(&ssrc.to_be_bytes().to_vec()));
        assert_eq!(call.state(), VoiceSessionState::Ended);
        assert!(backend.get_session(&call.id).is_none());
    }
    assert!(control.try_recv(&mut [0; 128]).is_err());
    Ok(())
}

#[tokio::test]
async fn bad_addresses_and_invalid_payloads_leave_no_session() -> Result {
    for bad in [
        json!(null),
        json!("host:port"),
        json!([HOST, -1]),
        json!([HOST, 65536]),
        json!([HOST, 0]),
    ] {
        let backend = RtpVoiceBackend::default();
        let mut meta = Metadata::new();
        meta.insert("remote_addr".into(), bad);
        let room = RoomId::new("room")?;
        assert!(
            backend
                .connect(
                    &room,
                    &ParticipantId::new("p")?,
                    &ChannelId::new("voice")?,
                    Some(meta)
                )
                .await
                .is_err()
        );
        assert_eq!(backend.list_sessions(&room), Vec::new());
    }
    for invalid in [
        options(99),
        RtpVoiceBackendOptions {
            clock_rate: 16_000,
            ..options(9)
        },
        RtpVoiceBackendOptions {
            dtmf_payload_type: 8,
            ..options(8)
        },
        RtpVoiceBackendOptions {
            clock_rate: 0,
            ..options(0)
        },
    ] {
        assert!(connect(&RtpVoiceBackend::new(invalid), 3000).await.is_err());
    }
    Ok(())
}

#[tokio::test]
async fn stale_stream_cleanup_cannot_cancel_replacement() -> Result {
    let (peer, _control) = pair().await?;
    let backend = RtpVoiceBackend::default();
    let call = connect(&backend, peer.local_addr()?.port()).await?;
    let start = || backend.send_audio(&call, VoiceAudio::Stream(Box::pin(stream::pending())));
    let mut old = start();
    let mut current = start();
    for future in [&mut old, &mut current] {
        tokio::select! {
            biased;
            value=future=>return Err(format!("unexpected completion {value:?}").into()),
            ()=tokio::task::yield_now()=>{}
        }
    }
    timeout(WAIT, old).await??;
    assert!(backend.is_playing(&call));
    backend.disconnect(&call).await?;
    timeout(WAIT, current).await??;
    assert!(!backend.is_playing(&call));
    Ok(())
}

#[tokio::test]
async fn receive_callback_can_disconnect_its_own_session() -> Result {
    let (peer, _control) = pair().await?;
    let backend = Arc::new(RtpVoiceBackend::new(options(0)));
    let weak = Arc::downgrade(&backend);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let off = backend
        .on_audio_received(Arc::new(move |session, _pcm| {
            let weak = std::sync::Weak::clone(&weak);
            let tx = tx.clone();
            Box::pin(async move {
                weak.upgrade().unwrap().disconnect(&session).await?;
                tx.send(session.state())?;
                Ok(())
            })
        }))
        .unwrap();
    let call = connect(&backend, peer.local_addr()?.port()).await?;
    backend
        .send_audio(&call, VoiceAudio::Bytes(vec![0; 320].into()))
        .await?;
    let (_, addr) = timeout(WAIT, peer.recv_from(&mut [0; 512])).await??;
    for n in 0u16..10 {
        let packet = Packet {
            payload_type: 0,
            payload: vec![255; 160],
            ssrc: 88,
            timestamp: u32::from(n) * 160,
            sequence: n,
            ..Packet::default()
        };
        peer.send_to(&packet.encode()?, addr).await?;
    }
    assert_eq!(
        timeout(WAIT, rx.recv()).await?,
        Some(VoiceSessionState::Ended)
    );
    off();
    assert!(rx.is_empty());
    assert!(backend.get_session(&call.id).is_none());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn media_waits_for_session_ready_observers() -> Result {
    let (peer, _control) = pair().await?;
    let remote = peer.local_addr()?.port();
    let peer = peer.into_std()?;
    let (media, control) = pair().await?;
    let target = media.local_addr()?;
    drop((media, control));
    let backend = RtpVoiceBackend::new(RtpVoiceBackendOptions {
        local_addr: (HOST.into(), target.port()),
        ..options(0)
    });
    let (tx, mut events) = mpsc::unbounded_channel();
    let audio = tx.clone();
    let off = backend
        .on_audio_received(Arc::new(move |_, _| {
            let _ = audio.send("audio");
            Box::pin(async { Ok(()) })
        }))
        .unwrap();
    let ready = backend
        .on_session_ready(Arc::new(move |_| {
            // Simulate an early talker while the application is still binding the room.
            for n in 0u16..10 {
                let packet = Packet {
                    payload_type: 0,
                    payload: vec![255; 160],
                    ssrc: 88,
                    timestamp: u32::from(n) * 160,
                    sequence: n,
                    ..Packet::default()
                };
                peer.send_to(&packet.encode().unwrap(), target).unwrap();
            }
            std::thread::sleep(Duration::from_millis(50));
            tx.send("ready").unwrap();
        }))
        .unwrap();
    let call = connect(&backend, remote).await?;
    assert_eq!(timeout(WAIT, events.recv()).await?, Some("ready"));
    assert_eq!(timeout(WAIT, events.recv()).await?, Some("audio"));
    ready();
    off();
    backend.disconnect(&call).await
}

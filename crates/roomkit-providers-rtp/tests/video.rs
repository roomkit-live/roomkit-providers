//! Independent UDP endpoints exercise the public call and its video facet.
use aiortp::rtp::Packet;
use roomkit::{
    ChannelError,
    video::{AudioVideoBackend, VideoOutput, VideoSessionState},
    voice::{VoiceBackend, VoiceSessionState},
};
use roomkit_providers_rtp::{RtpVideoBackend, RtpVideoBackendOptions, RtpVoiceBackendOptions};
use std::{net::Ipv4Addr, sync::Arc, time::Duration};
use tokio::{net::UdpSocket, sync::mpsc, time::timeout};

const LOCAL: Ipv4Addr = Ipv4Addr::LOCALHOST;
const WAIT: Duration = Duration::from_secs(2);
type Result<T = ()> = std::result::Result<T, ChannelError>;

fn options(audio: u16, video: u16) -> RtpVideoBackendOptions {
    let local = LOCAL.to_string();
    RtpVideoBackendOptions {
        voice: RtpVoiceBackendOptions {
            local_addr: (local.clone(), 0),
            remote_addr: Some((local.clone(), audio)),
            ..Default::default()
        },
        video_local_addr: (local.clone(), 0),
        video_remote_addr: Some((local, video)),
        ..Default::default()
    }
}

#[tokio::test]
async fn shared_call_sends_and_receives_fragmented_access_units() -> Result {
    let audio = UdpSocket::bind((LOCAL, 0)).await?;
    let peer = UdpSocket::bind((LOCAL, 0)).await?;
    let phone = RtpVideoBackend::new(options(
        audio.local_addr()?.port(),
        peer.local_addr()?.port(),
    ));
    assert_eq!(phone.name(), "RTP-AV");
    let video = phone.video();
    let (tx, mut frames) = mpsc::unbounded_channel();
    video.add_video_tap(Arc::new(move |track, f| drop(tx.send((track, f)))));
    let call = phone
        .connect(
            &"room".try_into()?,
            &"peer".try_into()?,
            &"av".try_into()?,
            None,
        )
        .await?;
    let track = video.for_call(&call)?.ok_or("missing video")?;
    assert_eq!(track.metadata["backend"], "rtp-av");
    let mut data = vec![0, 0, 1, 0x67, 1, 0, 0, 0, 1, 0x65];
    data.extend([42; 3600]);
    video
        .send_video(&track, VideoOutput::Bytes(data.into()))
        .await?;
    let mut buf = [0; 2048];
    let mut fragments = 0;
    loop {
        let (n, addr) = timeout(WAIT, peer.recv_from(&mut buf)).await??;
        let bytes = buf.get(..n).ok_or("invalid datagram")?;
        let packet = Packet::parse(bytes)?;
        assert_eq!(packet.payload_type, 96);
        assert_eq!(packet.timestamp, 0);
        peer.send_to(bytes, addr).await?;
        fragments += 1;
        if packet.marker {
            break;
        }
    }
    assert!(fragments >= 4);
    let (first, header) = timeout(WAIT, frames.recv()).await?.ok_or("no SPS")?;
    assert!(Arc::ptr_eq(&first, &track));
    assert_eq!(header.data.as_ref(), &[0x67, 1]);
    let (_, picture) = timeout(WAIT, frames.recv()).await?.ok_or("no IDR")?;
    assert_eq!(picture.sequence, 1);
    assert!(picture.keyframe);
    assert_eq!(picture.data.len(), 3601);
    assert_eq!(picture.data.first(), Some(&0x65));
    let (done, mut ends) = mpsc::unbounded_channel();
    let off = phone
        .on_client_disconnected(Arc::new(move |session| drop(done.send(session))))
        .ok_or("missing end callback")?;
    video.disconnect(&track).await?;
    phone.disconnect(&call).await?;
    assert!(Arc::ptr_eq(&ends.try_recv()?, &call));
    assert!(ends.try_recv().is_err());
    off();
    assert_eq!(call.state(), VoiceSessionState::Ended);
    assert_eq!(*track.state.borrow(), VideoSessionState::Ended);
    assert!(phone.get_session(&call.id).is_none());
    assert!(video.get_session(&call.id).is_none());
    Ok(())
}

async fn pair() -> Result<(UdpSocket, UdpSocket)> {
    for _ in 0..100 {
        let a = UdpSocket::bind((LOCAL, 0)).await?;
        let port = a.local_addr()?.port();
        if port.is_multiple_of(2)
            && let Ok(b) = UdpSocket::bind((LOCAL, port + 1)).await
        {
            return Ok((a, b));
        }
    }
    Err("missing adjacent ports".into())
}

#[tokio::test]
async fn feedback_returns_from_the_advertised_pair_and_retransmits_the_same_packet() -> Result {
    use aiortp::rtcp::{Block, pack_nack};
    let (peer, control) = pair().await?;
    let phone = RtpVideoBackend::new(options(25000, peer.local_addr()?.port()));
    let video = phone.video();
    let (tx, mut frames) = mpsc::unbounded_channel();
    video.on_video_received(Arc::new(move |_, frame| drop(tx.send(frame))));
    let call = phone
        .connect(
            &"room".try_into()?,
            &"peer".try_into()?,
            &"av".try_into()?,
            None,
        )
        .await?;
    let track = video.for_call(&call)?.ok_or("missing video")?;
    video
        .send_video(&track, VideoOutput::Bytes(vec![0x65, 17].into()))
        .await?;
    let mut buf = [0; 128];
    let (n, source) = timeout(WAIT, peer.recv_from(&mut buf)).await??;
    let original = buf.get(..n).ok_or("bad packet")?.to_vec();
    let packet = Packet::parse(&original)?;
    peer.send_to(&original, source).await?;
    timeout(WAIT, frames.recv()).await?.ok_or("no frame")?;
    video.request_keyframe(&track);
    let (n, addr) = timeout(WAIT, control.recv_from(&mut buf)).await??;
    assert_eq!(addr.port(), source.port() + 1);
    let feedback = Block::parse_compound(buf.get(..n).ok_or("bad PLI")?)?;
    let pli = feedback.first().ok_or("missing PLI")?;
    assert_eq!((pli.kind, pli.count), (206, 1));
    let mut payload = pli.payload.clone();
    payload.extend(pack_nack(&[packet.sequence]));
    let nack = Block {
        kind: 205,
        count: 1,
        payload,
    };
    control.send_to(&nack.encode()?, addr).await?;
    let (n, _) = timeout(WAIT, peer.recv_from(&mut buf)).await??;
    assert_eq!(buf.get(..n), Some(original.as_slice()));
    phone.close().await
}

#[tokio::test]
async fn stream_and_bridge_use_session_destinations_and_wrap_the_clock() -> Result {
    use roomkit::video::{VideoChunk, VideoChunkOptions, VideoFrame, VideoFrameOptions};
    let (a, _) = pair().await?;
    let (b, _) = pair().await?;
    let phone = RtpVideoBackend::new(options(25000, a.local_addr()?.port()));
    let video = phone.video();
    let room = "room".try_into()?;
    let channel = "av".try_into()?;
    let one = phone
        .connect(&room, &"a".try_into()?, &channel, None)
        .await?;
    let meta = [(
        "video_remote_addr".into(),
        serde_json::json!([LOCAL, b.local_addr()?.port()]),
    )]
    .into_iter()
    .collect();
    let two = phone
        .connect(&room, &"b".try_into()?, &channel, Some(meta))
        .await?;
    let first = video.for_call(&one)?.ok_or("missing a")?;
    let second = video.for_call(&two)?.ok_or("missing b")?;
    let chunk = VideoChunk::new(
        vec![0x65, 1].into(),
        VideoChunkOptions {
            timestamp_ms: Some(125.0),
            ..Default::default()
        },
    )?;
    video
        .send_video(
            &first,
            VideoOutput::Stream(Box::pin(futures_util::stream::iter([Ok(chunk)]))),
        )
        .await?;
    let frame = VideoFrame::new(
        vec![0x65, 2].into(),
        VideoFrameOptions {
            timestamp_ms: Some(50_000_000.0),
            ..Default::default()
        },
    )?;
    Arc::clone(&video).send_video_sync(Arc::clone(&second), frame);
    for (peer, ts, data) in [(&a, 11250, 1), (&b, 205_032_704, 2)] {
        let mut buf = [0; 128];
        let (n, _) = timeout(WAIT, peer.recv_from(&mut buf)).await??;
        let packet = Packet::parse(buf.get(..n).ok_or("bad packet")?)?;
        assert_eq!(packet.timestamp, ts);
        assert_eq!(packet.payload, [0x65, data]);
    }
    phone.disconnect(&one).await?;
    assert!(
        video
            .send_video(&first, VideoOutput::Bytes(vec![1].into()))
            .await
            .is_err()
    );
    assert_eq!(video.list_sessions(&room).len(), 1);
    phone.close().await?;
    assert_eq!(*second.state.borrow(), VideoSessionState::Ended);
    Ok(())
}

#[tokio::test]
async fn failed_audio_or_video_setup_leaves_no_session_or_reserved_pair() -> Result {
    let (media, control) = pair().await?;
    let port = media.local_addr()?.port();
    let mut config = options(24000, 25000);
    config.video_local_addr.1 = port;
    config.voice.remote_addr = None;
    let phone = RtpVideoBackend::new(config);
    let room = "room".try_into()?;
    let meta = Some(
        [("remote_addr".into(), serde_json::json!([LOCAL, 24000]))]
            .into_iter()
            .collect(),
    );
    assert!(
        phone
            .connect(&room, &"a".try_into()?, &"av".try_into()?, meta)
            .await
            .is_err()
    );
    drop((media, control));
    assert!(
        phone
            .connect(&room, &"a".try_into()?, &"av".try_into()?, None)
            .await
            .is_err()
    );
    assert_eq!(phone.list_sessions(&room).len(), 0);
    assert_eq!(phone.video().list_sessions(&room).len(), 0);
    let _reused = UdpSocket::bind((LOCAL, port)).await?;
    phone.close().await
}

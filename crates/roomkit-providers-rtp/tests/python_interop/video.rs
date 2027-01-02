//! Echo one fragmented IDR sent by Python, over a direct pair or a negotiated call.
use roomkit::{ChannelError, video::AudioVideoBackend, voice::VoiceBackend};
use roomkit_providers_rtp::{
    RtpVideoBackend, RtpVideoBackendOptions, RtpVoiceBackendOptions,
    sip::{SipVideoBackend, SipVideoBackendOptions, SipVoiceBackendOptions},
};
use std::{
    env,
    io::{self, Write},
    net::Ipv4Addr,
    sync::Arc,
};
use tokio::sync::mpsc;

type Result<T = ()> = std::result::Result<T, ChannelError>;

pub(super) async fn run() -> Result {
    let local = Ipv4Addr::LOCALHOST;
    let (ready, mut calls) = mpsc::unbounded_channel();
    let direct = env::args().nth(2);
    let signaling = direct.is_none();
    let phone: Arc<dyn AudioVideoBackend> = if let Some(remote) = direct {
        let backend = RtpVideoBackend::new(RtpVideoBackendOptions {
            voice: RtpVoiceBackendOptions {
                local_addr: (local.to_string(), 0),
                remote_addr: Some((local.to_string(), 24000)),
                ..Default::default()
            },
            video_local_addr: (local.to_string(), 0),
            video_remote_addr: Some((local.to_string(), remote.parse()?)),
            ..Default::default()
        });
        let call = backend
            .connect(
                &"room".try_into()?,
                &"sender".try_into()?,
                &"av".try_into()?,
                None,
            )
            .await?;
        let track = backend.video().for_call(&call)?.ok_or("missing video")?;
        let port = track
            .metadata
            .get("video_local_addr")
            .and_then(|addr| addr.get(1))
            .ok_or("missing address")?
            .as_u64()
            .ok_or("missing port")?;
        ready.send(call)?;
        writeln!(io::stdout(), "{port}")?;
        Arc::new(backend)
    } else {
        let backend = SipVideoBackend::new(SipVideoBackendOptions {
            voice: SipVoiceBackendOptions {
                local_sip_addr: (local, 0).into(),
                ..Default::default()
            },
            ..Default::default()
        });
        let _off = backend.on_call(Arc::new(move |s| drop(ready.send(s))));
        let port = backend.start().await?.port();
        writeln!(io::stdout(), "{port}")?;
        Arc::new(backend)
    };
    let video = phone.video();
    let (tx, mut rx) = mpsc::unbounded_channel();
    video.on_video_received(Arc::new(move |track, frame| drop(tx.send((track, frame)))));
    let (end, mut ended) = mpsc::unbounded_channel();
    video.on_client_disconnected(Arc::new(move |track| drop(end.send(track))));
    io::stdout().flush()?;
    let call = calls.recv().await.ok_or("missing voice call")?;
    let (track, frame) = rx.recv().await.ok_or("missing video frame")?;
    assert_eq!(track.id, call.id);
    assert_eq!(frame.codec, "h264");
    assert!(frame.keyframe);
    assert_eq!(frame.timestamp_ms, Some(100.0));
    assert!(frame.data.len() > 1400);
    video.send_video_sync(track, frame);
    if signaling {
        assert_eq!(ended.recv().await.ok_or("missing video end")?.id, call.id);
    }
    phone.close().await
}

//! Opt-in calls to an isolated loopback Asterisk instance.
#![cfg(feature = "sip")]

use roomkit::{
    ChannelError,
    voice::{VoiceAudio, VoiceBackend},
};
use roomkit_providers_rtp::sip::{
    DialOptions, SipDigestAuth, SipVoiceBackend, SipVoiceBackendOptions, TransferOptions,
};
use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};
use tokio::{sync::mpsc, time::timeout};

type Result<T = ()> = std::result::Result<T, ChannelError>;
const WAIT: Duration = Duration::from_secs(4);

fn split() -> bool {
    std::env::var("ROOMKIT_TEST_SPLIT_PBX").as_deref() == Ok("1")
}

fn pbx() -> SocketAddr {
    ([127, 0, 0, if split() { 2 } else { 1 }], 25066).into()
}
fn phone() -> SipVoiceBackend {
    let bind = if split() {
        Ipv4Addr::UNSPECIFIED
    } else {
        Ipv4Addr::LOCALHOST
    };
    SipVoiceBackend::new(SipVoiceBackendOptions {
        local_sip_addr: (bind, 0).into(),
        local_rtp_ip: bind.into(),
        trusted_peers: split().then(|| vec![pbx()]),
        trusted_media_ips: split().then(|| vec![[127, 0, 0, 3].into()]),
        ..Default::default()
    })
}
fn options(codec: u8) -> Result<DialOptions> {
    let password = std::env::var("ROOMKIT_TEST_PBX_PASSWORD")?;
    Ok(DialOptions {
        codec,
        timeout: WAIT,
        auth: Some(SipDigestAuth::new("caller", password)),
        ..Default::default()
    })
}

#[tokio::test]
#[ignore = "requires the local Asterisk test fixture"]
async fn authenticated_echo_all_codecs() -> Result {
    let caller = phone();
    let (tx, mut audio) = mpsc::unbounded_channel();
    let off = caller
        .on_audio_received(Arc::new(move |s, pcm| {
            let result = tx.send((s.id.clone(), pcm));
            Box::pin(async move {
                result?;
                Ok(())
            })
        }))
        .ok_or("no audio callbacks")?;
    caller.start().await?;
    for codec in [0, 8, 9] {
        let call = caller
            .dial(
                &format!("sip:600@{}", pbx()),
                "sip:caller@127.0.0.1",
                pbx(),
                options(codec)?,
            )
            .await?;
        let pcm = 1000_i16
            .to_le_bytes()
            .repeat(if codec == 9 { 3200 } else { 1600 });
        caller
            .send_audio(&call, VoiceAudio::Bytes(pcm.into()))
            .await?;
        timeout(WAIT, async {
            while let Some((id, frame)) = audio.recv().await {
                if id != call.id {
                    continue;
                }
                if frame
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .any(|sample| (950..=1050).contains(&i16::from_le_bytes(*sample)))
                {
                    return Ok(());
                }
            }
            Result::Err("no echo".into())
        })
        .await??;
        caller.disconnect(&call).await?;
    }
    off();
    caller.close().await?;
    Ok(())
}

async fn exchange(
    sender: &SipVoiceBackend,
    call: &roomkit::voice::VoiceSession,
    other: &SipVoiceBackend,
    value: i16,
) -> Result {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let stop = other
        .on_audio_received(Arc::new(move |_, pcm| {
            let result = tx.send(pcm);
            Box::pin(async move {
                result?;
                Ok(())
            })
        }))
        .ok_or("missing audio callback")?;
    sender
        .send_audio(
            call,
            VoiceAudio::Bytes(value.to_le_bytes().repeat(1600).into()),
        )
        .await?;
    timeout(WAIT, async {
        while let Some(frame) = rx.recv().await {
            if frame
                .as_chunks::<2>()
                .0
                .iter()
                .any(|s| i16::from_le_bytes(*s).abs_diff(value) < 110)
            {
                return Ok(());
            }
        }
        Result::Err("missing peer audio".into())
    })
    .await??;
    stop();
    Ok(())
}

#[tokio::test]
#[ignore = "requires the local Asterisk test fixture"]
async fn call_a_registered_extension() -> Result {
    let caller = phone();
    let desk = phone();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let off = desk.on_call(Arc::new(move |s| drop(tx.send(s))));
    let (tx, mut ends) = mpsc::unbounded_channel();
    let stop = desk.on_call_disconnected(Arc::new(move |s| drop(tx.send(s))));
    caller.start().await?;
    desk.start().await?;
    desk.register(
        pbx(),
        "desk",
        &std::env::var("ROOMKIT_TEST_PBX_PASSWORD")?,
        roomkit_providers_rtp::sip::RegisterOptions::default(),
    )
    .await?;
    let out = caller
        .dial(
            &format!("sip:602@{}", pbx()),
            "sip:caller@127.0.0.1",
            pbx(),
            options(8)?,
        )
        .await?;
    let incoming = timeout(WAIT, rx.recv()).await?.ok_or("no incoming call")?;
    exchange(&caller, &out, &desk, 1000).await?;
    exchange(&desk, &incoming, &caller, -2000).await?;
    caller.disconnect(&out).await?;
    let ended = timeout(WAIT, ends.recv()).await?.ok_or("no hangup")?;
    assert!(Arc::ptr_eq(&incoming, &ended));
    stop();
    off();
    desk.close().await?;
    caller.close().await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires the local Asterisk test fixture"]
async fn authenticated_pbx_cannot_redirect_to_an_unlisted_relay() -> Result {
    if !split() {
        return Ok(());
    }
    let caller = SipVoiceBackend::new(SipVoiceBackendOptions {
        local_sip_addr: (Ipv4Addr::UNSPECIFIED, 0).into(),
        trusted_peers: Some(vec![pbx()]),
        ..Default::default()
    });
    caller.start().await?;
    let result = caller
        .dial(
            &format!("sip:600@{}", pbx()),
            "sip:caller@127.0.0.1",
            pbx(),
            options(8)?,
        )
        .await;
    assert!(matches!(result, Err(err) if err.to_string().contains("media destination")));
    caller.close().await
}

async fn extension(
    user: &str,
) -> Result<(
    SipVoiceBackend,
    mpsc::UnboundedReceiver<Arc<roomkit::voice::VoiceSession>>,
)> {
    let phone = phone();
    let (tx, rx) = mpsc::unbounded_channel();
    let _off = phone.on_call(Arc::new(move |s| drop(tx.send(s))));
    phone.start().await?;
    phone
        .register(
            pbx(),
            user,
            &std::env::var("ROOMKIT_TEST_PBX_PASSWORD")?,
            roomkit_providers_rtp::sip::RegisterOptions::default(),
        )
        .await?;
    Ok((phone, rx))
}

#[tokio::test]
#[ignore = "requires the local Asterisk test fixture"]
async fn transfer_the_registered_desk_to_another_extension() -> Result {
    let caller = phone();
    caller.start().await?;
    let (desk, mut calls) = extension("desk").await?;
    let (other, mut arrivals) = extension("other").await?;
    let out = caller
        .dial(
            &format!("sip:602@{}", pbx()),
            "sip:caller@127.0.0.1",
            pbx(),
            options(0)?,
        )
        .await?;
    let incoming = timeout(WAIT, calls.recv()).await?.ok_or("missing desk")?;
    exchange(&caller, &out, &desk, 1000).await?;
    let target = format!("sip:603@{}", pbx());
    let result = caller
        .blind_transfer(&out, &target, TransferOptions { timeout: WAIT })
        .await?;
    assert_eq!(result, Some(200));
    caller.disconnect(&out).await?;
    let transferred = timeout(WAIT, arrivals.recv())
        .await?
        .ok_or("missing transfer")?;
    exchange(&other, &transferred, &desk, -2000).await?;
    exchange(&desk, &incoming, &other, 2000).await?;
    desk.close().await?;
    other.close().await?;
    caller.close().await
}

#[tokio::test]
#[ignore = "requires the local Asterisk test fixture"]
async fn realtime_model_audio_round_trips_through_the_pbx() -> Result {
    use roomkit::model::{ChannelId, ParticipantId, RoomId};
    use roomkit_providers_rtp::sip::SipRealtimeTransport;
    use roomkit_realtime::{
        MockRealtimeProvider, RealtimeVoiceChannel, RealtimeVoiceChannelOptions,
    };

    let phone = Arc::new(phone());
    phone.start().await?;
    let model = Arc::new(MockRealtimeProvider::default());
    let transport = Arc::new(SipRealtimeTransport::new(Arc::clone(&phone)));
    let channel = RealtimeVoiceChannel::new(
        ChannelId::new("realtime")?,
        Arc::<MockRealtimeProvider>::clone(&model),
        Arc::<SipRealtimeTransport>::clone(&transport),
        RealtimeVoiceChannelOptions {
            input_sample_rate: 16000,
            output_sample_rate: 24000,
            ..Default::default()
        },
    )?;
    let (tx, mut audio) = mpsc::unbounded_channel();
    let off = transport
        .on_audio_received(Arc::new(move |session, _| {
            drop(tx.send(session));
            Box::pin(async { Ok(()) })
        }))
        .ok_or("no realtime audio")?;
    for codec in [0, 8, 9] {
        let call = phone
            .dial(
                &format!("sip:600@{}", pbx()),
                "sip:caller@127.0.0.1",
                pbx(),
                options(codec)?,
            )
            .await?;
        let rt = channel
            .start_session(
                RoomId::new("room")?,
                ParticipantId::new("caller")?,
                Arc::clone(&call),
                roomkit_realtime::StartSessionOptions::default(),
            )
            .await?;
        let rate = if codec == 9 { 16000 } else { 8000 };
        assert_eq!(rt.metadata.lock().unwrap()["transport_sample_rate"], rate);
        model.simulate_response_start(&rt).await?;
        model
            .simulate_audio(&rt, 1000_i16.to_le_bytes().repeat(4800).into())
            .await?;
        model.simulate_response_end(&rt).await?;
        timeout(WAIT, async {
            while let Some(session) = audio.recv().await {
                if Arc::ptr_eq(&session, &rt)
                    && model.sent_audio().iter().any(|(id, frame)| {
                        *id == rt.id
                            && frame
                                .as_chunks::<2>()
                                .0
                                .iter()
                                .any(|s| i16::from_le_bytes(*s).abs_diff(1000) < 100)
                    })
                {
                    return Ok(());
                }
            }
            Result::Err("no audio returned to model".into())
        })
        .await??;
        channel
            .wait_idle(&rt.room_id, &roomkit_realtime::WaitIdleOptions::default())
            .await?;
        assert!(timeout(WAIT, transport.wait_playback(&rt)).await??);
        channel.end_session(&rt).await;
        assert!(phone.get_session(&call.id).is_some());
        phone.disconnect(&call).await?;
    }
    off();
    channel.close().await;
    phone.close().await?;
    Ok(())
}

//! A real SIP call attached to a realtime channel with an in-memory model.
#![cfg(feature = "sip")]

use roomkit::{
    ChannelError,
    model::{ChannelId, ParticipantId, RoomId},
    voice::{VoiceAudio, VoiceBackend, VoiceSession, VoiceSessionState},
};
use roomkit_providers_rtp::sip::{
    DialOptions, SipRealtimeTransport, SipVoiceBackend, SipVoiceBackendOptions,
};
use roomkit_realtime::{MockRealtimeProvider, RealtimeVoiceChannel, RealtimeVoiceChannelOptions};
use std::{net::Ipv4Addr, sync::Arc, time::Duration};
use tokio::{sync::mpsc, time::timeout};

type Result<T = ()> = std::result::Result<T, ChannelError>;
const WAIT: Duration = Duration::from_secs(3);

fn phone() -> Arc<SipVoiceBackend> {
    Arc::new(SipVoiceBackend::new(SipVoiceBackendOptions {
        local_sip_addr: (Ipv4Addr::LOCALHOST, 0).into(),
        ..Default::default()
    }))
}

async fn dial(
    caller: &SipVoiceBackend,
    desk: &SipVoiceBackend,
    codec: u8,
) -> Result<(Arc<VoiceSession>, Arc<VoiceSession>)> {
    let (tx, mut incoming) = mpsc::unbounded_channel();
    let off = desk.on_call(Arc::new(move |s| drop(tx.send(s))));
    caller.start().await?;
    let call = caller
        .dial(
            "sip:desk@127.0.0.1",
            "sip:caller@127.0.0.1",
            desk.start().await?,
            DialOptions {
                codec,
                timeout: WAIT,
                ..Default::default()
            },
        )
        .await?;
    let leg = timeout(WAIT, incoming.recv())
        .await?
        .ok_or("no incoming call")?;
    off();
    Ok((call, leg))
}

#[tokio::test]
async fn partial_packets_drain_on_response_end() -> Result {
    let (caller, desk) = (phone(), phone());
    let transport = Arc::new(SipRealtimeTransport::new(Arc::clone(&desk)));
    assert_eq!(transport.name(), "SIPRealtimeTransport");
    assert!(transport.supports_playback_callback());
    let model = Arc::new(MockRealtimeProvider::default());
    let channel = RealtimeVoiceChannel::new(
        ChannelId::new("realtime")?,
        Arc::<MockRealtimeProvider>::clone(&model),
        Arc::<SipRealtimeTransport>::clone(&transport),
        RealtimeVoiceChannelOptions {
            input_sample_rate: 8000,
            output_sample_rate: 8000,
            transport_sample_rate: Some(16000),
            ..Default::default()
        },
    )?;
    let (tx, mut events) = mpsc::unbounded_channel();
    let off = transport
        .on_audio_played(Arc::new(move |s, frame| {
            drop(tx.send((s, frame.clone())));
        }))
        .ok_or("no playback callback")?;
    let (call, leg) = dial(&caller, &desk, 0).await?;
    let active = channel
        .start_session(
            RoomId::new("room")?,
            ParticipantId::new("user")?,
            Arc::clone(&leg),
            roomkit_realtime::StartSessionOptions::default(),
        )
        .await?;
    assert_eq!(
        active.metadata.lock().unwrap()["transport_sample_rate"],
        8000
    );
    model.simulate_response_start(&active).await?;
    for count in [50, 190] {
        model
            .simulate_audio(&active, 1000_i16.to_le_bytes().repeat(count).into())
            .await?;
    }
    model.simulate_response_end(&active).await?;
    timeout(
        WAIT,
        channel.wait_idle(
            &active.room_id,
            &roomkit_realtime::WaitIdleOptions::default(),
        ),
    )
    .await??;
    assert!(timeout(WAIT, transport.wait_playback(&active)).await??);
    for valid in [320, 160, 0] {
        let (session, frame) = events.try_recv()?;
        assert!(Arc::ptr_eq(&session, &active));
        assert_eq!(frame.sample_rate, 8000);
        assert_eq!(frame.metadata["played_bytes"], valid);
        assert_eq!(frame.metadata["playback_ended"], valid == 0);
        if valid != 0 {
            assert_eq!(frame.data.len(), 320);
            assert_eq!(
                frame.data[..valid],
                1000_i16.to_le_bytes().repeat(valid / 2)
            );
            assert!(frame.data[valid..].iter().all(|sample| *sample == 0));
        }
    }
    assert!(events.is_empty());
    assert!(!transport.is_playing(&active));
    off();
    channel.close().await;
    assert_eq!(call.state(), VoiceSessionState::Active);
    caller.disconnect(&call).await?;
    desk.close().await?;
    caller.close().await?;
    Ok(())
}

fn session(id: &str) -> Result<Arc<VoiceSession>> {
    Ok(Arc::new(VoiceSession::new(
        id.into(),
        RoomId::new("test")?,
        ParticipantId::new("participant")?,
        ChannelId::new("realtime")?,
        roomkit::voice::VoiceSessionOptions::default(),
    )))
}

#[tokio::test]
async fn shared_listener_routes_only_the_bound_leg_and_survives_close() -> Result {
    let (caller, desk) = (phone(), phone());
    let transport = SipRealtimeTransport::new(Arc::clone(&desk));
    let (first, one) = dial(&caller, &desk, 8).await?;
    let (second, two) = dial(&caller, &desk, 9).await?;
    let a = session("a")?;
    let b = session("b")?;
    assert!(
        transport
            .accept(Arc::clone(&a), Arc::clone(&first))
            .await
            .is_err()
    );
    assert!(
        transport
            .accept_shared(Arc::clone(&a), Arc::new(42))
            .await
            .is_err()
    );
    transport.accept(Arc::clone(&a), Arc::clone(&one)).await?;
    assert!(
        transport
            .accept(Arc::clone(&b), Arc::clone(&one))
            .await
            .is_err()
    );
    assert!(
        transport
            .accept(session("a")?, Arc::clone(&two))
            .await
            .is_err()
    );
    transport.accept(Arc::clone(&b), Arc::clone(&two)).await?;
    let (tx, mut received) = mpsc::unbounded_channel();
    let off = transport
        .on_audio_received(Arc::new(move |s, data| {
            drop(tx.send((s, data.len())));
            Box::pin(async { Ok(()) })
        }))
        .ok_or("missing input")?;
    let (tx, mut ends) = mpsc::unbounded_channel();
    let stop = transport
        .on_client_disconnected(Arc::new(move |s| drop(tx.send(s))))
        .ok_or("missing disconnect")?;
    let neighbor = SipRealtimeTransport::new(Arc::clone(&desk));
    neighbor.close().await?;
    neighbor.close().await?;
    assert!(
        neighbor
            .accept(session("closed")?, Arc::clone(&one))
            .await
            .is_err()
    );
    transport.disconnect(session("a")?.as_ref()).await?;
    // The change of RTP timestamp closes the preceding jitter-buffer frame.
    for (call, rt, size) in [(&first, &a, 320), (&second, &b, 640)] {
        caller
            .send_audio(call, VoiceAudio::Bytes(vec![1; size * 2].into()))
            .await?;
        let (s, length) = timeout(WAIT, received.recv()).await?.ok_or("no audio")?;
        assert!(Arc::ptr_eq(&s, rt));
        assert_eq!(length, size);
    }
    caller.disconnect(&first).await?;
    let ended = timeout(WAIT, ends.recv()).await?.ok_or("no hangup")?;
    assert!(Arc::ptr_eq(&ended, &a));
    transport
        .send_audio(&a, VoiceAudio::Bytes(vec![0; 320].into()))
        .await?;
    assert!(!transport.is_playing(&a));
    assert!(transport.wait_playback(&a).await?);
    assert!(transport.accept(session("late")?, one).await.is_err());
    transport.disconnect(&b).await?;
    assert_eq!(two.state(), VoiceSessionState::Active);
    transport.close().await?;
    let (tx, mut bye) = mpsc::unbounded_channel();
    let done = desk.on_call_disconnected(Arc::new(move |s| drop(tx.send(s))));
    caller.disconnect(&second).await?;
    assert!(Arc::ptr_eq(
        &timeout(WAIT, bye.recv()).await?.ok_or("no BYE")?,
        &two
    ));
    assert!(ends.is_empty());
    done();
    off();
    stop();
    caller.close().await?;
    desk.close().await?;
    Ok(())
}

#[tokio::test]
async fn interrupt_discards_unsent_samples_and_cuts_at_paced_position() -> Result {
    let (caller, desk) = (phone(), phone());
    let transport = Arc::new(SipRealtimeTransport::new(Arc::clone(&desk)));
    let model = Arc::new(MockRealtimeProvider::default());
    let channel = RealtimeVoiceChannel::new(
        ChannelId::new("rt")?,
        Arc::<MockRealtimeProvider>::clone(&model),
        Arc::<SipRealtimeTransport>::clone(&transport),
        RealtimeVoiceChannelOptions {
            input_sample_rate: 16000,
            output_sample_rate: 16000,
            ..Default::default()
        },
    )?;
    let (tx, mut events) = mpsc::unbounded_channel();
    let off = transport
        .on_audio_played(Arc::new(move |_, frame| {
            drop(tx.send(frame.clone()));
        }))
        .ok_or("missing playback")?;
    let (call, leg) = dial(&caller, &desk, 9).await?;
    let active = channel
        .start_session(
            RoomId::new("room")?,
            ParticipantId::new("user")?,
            Arc::clone(&leg),
            roomkit_realtime::StartSessionOptions::default(),
        )
        .await?;
    model.simulate_response_start(&active).await?;
    model.simulate_audio(&active, vec![2; 32000].into()).await?;
    model.simulate_response_end(&active).await?;
    for _ in 0..3 {
        let frame = timeout(WAIT, events.recv()).await?.ok_or("no playback")?;
        assert_eq!(frame.sample_rate, 16000);
        assert_eq!(frame.data.len(), 640);
    }
    assert!(transport.is_playing(&active));
    assert!(desk.is_playing(&leg));
    model.simulate_speech_start(&active).await?;
    let truncated = model
        .calls()
        .into_iter()
        .find(|c| c.method == "truncate_audio")
        .ok_or("missing truncation")?;
    let position = truncated.args["audio_end_ms"]
        .as_u64()
        .ok_or("no cut position")?;
    assert!(position > 0 && position < 1000);
    assert!(!transport.is_playing(&active));
    assert!(!transport.wait_playback(&active).await?);
    assert!(!desk.wait_playback(&leg).await?);
    model.simulate_speech_end(&active).await?;
    while !timeout(WAIT, events.recv())
        .await?
        .ok_or("no cut")?
        .data
        .is_empty()
    {}
    transport
        .send_audio(&active, VoiceAudio::Bytes(vec![3; 160].into()))
        .await?;
    transport.end_of_response(&active);
    transport
        .send_audio(&active, VoiceAudio::Bytes(vec![4; 320].into()))
        .await?;
    desk.end_of_response(&leg);
    assert!(timeout(WAIT, desk.wait_playback(&leg)).await??);
    for (len, value) in [(160, 3), (320, 4)] {
        let frame = events.try_recv()?;
        assert_eq!(frame.metadata["played_bytes"], len);
        assert_eq!(frame.data[..len], vec![value; len]);
        assert!(frame.data[len..].iter().all(|&b| b == 0));
        assert!(events.try_recv()?.data.is_empty());
    }
    assert!(events.is_empty());
    off();
    let (tx, mut ended) = mpsc::unbounded_channel();
    let unsubscribe = transport
        .on_client_disconnected(Arc::new(move |s| drop(tx.send(s))))
        .ok_or("no disconnect observer")?;
    caller.disconnect(&call).await?;
    let retired = timeout(WAIT, ended.recv())
        .await?
        .ok_or("missing remote hangup")?;
    assert!(Arc::ptr_eq(&retired, &active));
    assert_eq!(active.state(), VoiceSessionState::Ended);
    unsubscribe();
    channel.close().await;
    caller.close().await?;
    desk.close().await?;
    Ok(())
}

#[tokio::test]
async fn interrupt_from_playback_observer_preserves_event_order_and_releases_sender() -> Result {
    let (caller, desk) = (phone(), phone());
    let (call, leg) = dial(&caller, &desk, 0).await?;
    let transport = Arc::new(SipRealtimeTransport::new(Arc::clone(&desk)));
    let active = session("barge-in")?;
    transport.accept(Arc::clone(&active), leg).await?;
    let weak = Arc::downgrade(&transport);
    let off = transport
        .on_audio_played(Arc::new(move |s, frame| {
            if !frame.data.is_empty()
                && let Some(current) = weak.upgrade()
            {
                current.interrupt(&s);
            }
        }))
        .ok_or("missing playback")?;
    let (tx, mut events) = mpsc::unbounded_channel();
    let stop = transport
        .on_audio_played(Arc::new(move |_, frame| {
            let _ = tx.send(frame.data.len());
        }))
        .ok_or("missing playback")?;
    // A single upstream chunk larger than the bounded playout buffer.
    let audio = VoiceAudio::Bytes(vec![1; 320 * 200].into());
    timeout(WAIT, transport.send_audio(&active, audio)).await??;
    assert_eq!(timeout(WAIT, events.recv()).await?, Some(320));
    assert_eq!(timeout(WAIT, events.recv()).await?, Some(0));
    assert!(!transport.wait_playback(&active).await?);
    assert!(!transport.is_playing(&active));
    off();
    stop();
    transport.close().await?;
    caller.disconnect(&call).await?;
    caller.close().await?;
    desk.close().await?;
    Ok(())
}

#[tokio::test]
async fn local_sip_hangup_discards_a_partial_response_without_a_remote_event() -> Result {
    let (caller, desk) = (phone(), phone());
    let (call, leg) = dial(&caller, &desk, 0).await?;
    let transport = SipRealtimeTransport::new(Arc::clone(&desk));
    let active = session("local")?;
    transport
        .accept(Arc::clone(&active), Arc::clone(&leg))
        .await?;
    let (tx, ends) = mpsc::unbounded_channel();
    let off = transport
        .on_client_disconnected(Arc::new(move |s| drop(tx.send(s))))
        .ok_or("missing disconnect")?;
    transport
        .send_audio(&active, VoiceAudio::Bytes(vec![1; 60].into()))
        .await?;
    assert!(transport.is_playing(&active));
    assert!(desk.is_playing(&leg));
    desk.disconnect(&leg).await?;
    assert!(!transport.is_playing(&active));
    assert!(ends.is_empty());
    assert!(transport.wait_playback(&active).await?);
    off();
    transport.close().await?;
    caller.disconnect(&call).await?;
    desk.close().await?;
    caller.close().await?;
    Ok(())
}

#[tokio::test]
async fn wait_for_response_is_independent_of_trailing_silence() -> Result {
    let (caller, desk) = (phone(), phone());
    let (call, leg) = dial(&caller, &desk, 0).await?;
    let transport = SipRealtimeTransport::new(Arc::clone(&desk));
    let active = session("silence")?;
    transport
        .accept(Arc::clone(&active), Arc::clone(&leg))
        .await?;
    transport
        .send_audio(&active, VoiceAudio::Bytes(vec![1; 320].into()))
        .await?;
    transport.end_of_response(&active);
    // A full-duplex model can continue to send silence without a new boundary.
    transport
        .send_audio(&active, VoiceAudio::Bytes(vec![0; 160].into()))
        .await?;
    assert!(timeout(WAIT, transport.wait_playback(&active)).await??);
    assert!(desk.cancel_audio(&leg).await?);
    assert!(!transport.is_playing(&active));
    transport.close().await?;
    caller.disconnect(&call).await?;
    caller.close().await?;
    desk.close().await?;
    Ok(())
}

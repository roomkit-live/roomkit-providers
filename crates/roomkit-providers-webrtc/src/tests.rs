//! Exercise real DTLS, SCTP and media over loopback on dynamic payload types.
mod video;
use super::*;
use bytes::Bytes;
use opus::{Application, Channels, Decoder, Encoder};
use roomkit::voice::{AudioChunk, VoiceSessionOptions};
use rtc::{media::Sample, rtp_transceiver::rtp_sender::RtpCodecKind};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};
use webrtc::{
    data_channel::DataChannelEvent,
    media_stream::{
        track_local::static_sample::TrackLocalStaticSample,
        track_remote::{TrackRemote, TrackRemoteEvent},
    },
    peer_connection::{
        MediaEngine, PeerConnection, PeerConnectionBuilder, PeerConnectionEventHandler,
        RTCIceGatheringState, RTCSessionDescription, SettingEngineBuilder,
    },
};

struct Client {
    gathered: watch::Sender<bool>,
    tracks: mpsc::UnboundedSender<Arc<dyn TrackRemote>>,
}
#[async_trait::async_trait]
impl PeerConnectionEventHandler for Client {
    async fn on_ice_gathering_state_change(&self, state: RTCIceGatheringState) {
        if state == RTCIceGatheringState::Complete {
            self.gathered.send_replace(true);
        }
    }
    async fn on_track(&self, track: Arc<dyn TrackRemote>) {
        let _sent = self.tracks.send(track);
    }
}

fn session(id: &str) -> Arc<VoiceSession> {
    Arc::new(VoiceSession::new(
        id.into(),
        "room".parse().unwrap(),
        "human".parse().unwrap(),
        "voice".parse().unwrap(),
        VoiceSessionOptions::default(),
    ))
}

#[tokio::test]
async fn simultaneous_opus_calls() -> Result<(), ChannelError> {
    let backend = WebRtcVoiceBackend::default();
    tokio::time::timeout(Duration::from_secs(12), async {
        tokio::try_join!(exchange(&backend, "alice"), exchange(&backend, "bob"))?;
        Ok(())
    })
    .await?
}

async fn exchange(
    transport: &WebRtcVoiceBackend,
    participant: &'static str,
) -> Result<(), ChannelError> {
    let pt = 100;
    let (tracks, mut rx) = mpsc::unbounded_channel();
    let handler = Arc::new(Client {
        gathered: watch::channel(false).0,
        tracks,
    });
    let mut media = MediaEngine::default();
    media.register_codec(media::codec(pt), RtpCodecKind::Audio)?;
    let builder = PeerConnectionBuilder::new()
        .with_media_engine(media)
        .with_handler(Arc::<Client>::clone(&handler))
        .with_udp_addrs(vec!["127.0.0.1:0"])
        .with_setting_engine(
            SettingEngineBuilder::default()
                .with_multicast_dns_mode(rtc::ice::mdns::MulticastDnsMode::Disabled)
                .with_include_loopback_candidate(true)
                .build(),
        );
    let client = Box::pin(builder.build()).await?;
    let mic = media::speaker(1234, pt)?;
    client
        .add_track(Arc::<TrackLocalStaticSample>::clone(&mic))
        .await?;
    let dc = client.create_data_channel("text", None).await?;
    client
        .set_local_description(client.create_offer(None).await?)
        .await?;
    connection::signaled(&handler.gathered).await;
    let offer = client.local_description().await.unwrap().sdp;
    let config = WebRtcConfig {
        bind_address: ([127, 0, 0, 1], 0).into(),
        ..Default::default()
    };
    let (peer, answer) = WebRtcConnection::answer(offer, config).await?;
    let session = session(participant);
    transport
        .accept_shared(Arc::clone(&session), Arc::<WebRtcConnection>::clone(&peer))
        .await?;
    assert!(
        transport
            .attach(Arc::clone(&session), Arc::clone(&peer))
            .is_err()
    );
    let (received, mut audio) = mpsc::unbounded_channel();
    let _unsubscribe = transport.on_audio_received(Arc::new(move |session, data| {
        if session.id != participant {
            return Box::pin(async { Ok(()) });
        }
        let result = received.send((session.id.clone(), data));
        Box::pin(async move { Ok(result?) })
    }));
    transport
        .send_transcription(&session, "ready", Some("assistant"))
        .await?;
    client
        .set_remote_description(RTCSessionDescription::answer(answer)?)
        .await?;
    loop {
        match dc.poll().await {
            Some(DataChannelEvent::OnMessage(msg)) => {
                let notice: serde_json::Value = serde_json::from_slice(&msg.data)?;
                assert_eq!(notice["text"], "ready");
                break;
            }
            None => return Err("data channel closed".into()),
            _ => (),
        }
    }
    microphone(&mic, pt).await?;
    let (id, decoded) = audio.recv().await.unwrap();
    assert_eq!(id, participant);
    assert_eq!(decoded.len(), 1920);
    assert!(
        decoded
            .as_chunks::<2>()
            .0
            .iter()
            .any(|s| i16::from_le_bytes([s[0], s[1]]).unsigned_abs() > 2000)
    );
    let mut chunk = AudioChunk::new(decoded);
    chunk.sample_rate = 24_000;
    transport
        .send_audio(
            &session,
            VoiceAudio::Stream(Box::pin(futures_util::stream::iter([Ok(chunk)]))),
        )
        .await?;
    verify_speaker(rx.recv().await.unwrap(), pt).await?;
    transport.disconnect(&session).await?;
    peer.closed().await;
    assert!(transport.peer(&session).is_none());
    client.close().await?;
    Ok(())
}

#[tokio::test]
async fn interruption_discards_buffered_and_blocked_audio() {
    let queue = playback::Playback::default();
    let old = vec![17; playback::FRAME * 2 * 30];
    let mut writer = std::pin::pin!(queue.send(VoiceAudio::Bytes(old.into())));
    assert!(futures_util::poll!(&mut writer).is_pending());
    queue.interrupt(false);
    writer.await.unwrap();
    assert_eq!(queue.frame(), [0; playback::FRAME]);
    queue
        .send(VoiceAudio::Bytes(Bytes::from_static(&[42, 0])))
        .await
        .unwrap();
    queue.end();
    let frame = queue.frame();
    assert_eq!(frame[0], 42);
    assert!(frame[1..].iter().all(|sample| *sample == 0));
}

async fn microphone(mic: &TrackLocalStaticSample, pt: u8) -> Result<(), ChannelError> {
    let pcm: Vec<i16> = (0..960)
        .map(|i| if i % 96 < 48 { 9000 } else { -9000 })
        .collect();
    let mut encoder = Encoder::new(48_000, Channels::Mono, Application::Voip)?;
    let mut buffer = [0; 1200];
    let size = encoder.encode(&pcm, &mut buffer)?;
    let sample = Sample {
        data: Bytes::copy_from_slice(&buffer[..size]),
        duration: Duration::from_millis(20),
        ..Sample::new(Instant::now())
    };
    mic.write_sample(1234, pt, &sample, &[]).await?;
    Ok(())
}

async fn verify_speaker(speaker: Arc<dyn TrackRemote>, pt: u8) -> Result<(), ChannelError> {
    let mut output_codec = Decoder::new(48_000, Channels::Mono)?;
    let mut pcm = [0; 960];
    loop {
        if let Some(TrackRemoteEvent::OnRtpPacket(packet)) = speaker.poll().await {
            assert_eq!(packet.header.payload_type, pt);
            output_codec.decode(&packet.payload, &mut pcm, false)?;
            if pcm.iter().any(|sample| sample.unsigned_abs() > 1000) {
                break;
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn failed_or_cancelled_synthesis_discards_its_pending_samples() {
    use futures_util::{StreamExt, stream};
    let queue = playback::Playback::default();
    let mut chunk = AudioChunk::new(Bytes::from_static(&[10, 0, 15, 0]));
    chunk.sample_rate = playback::RATE;
    let source = stream::iter([Ok(chunk.clone()), Err("synthesis failed".into())]);
    assert!(
        queue
            .send(VoiceAudio::Stream(Box::pin(source)))
            .await
            .is_err()
    );
    assert!(!queue.playing());
    {
        let source = stream::iter([Ok(chunk)]).chain(stream::pending());
        let mut writer = std::pin::pin!(queue.send(VoiceAudio::Stream(Box::pin(source))));
        assert!(futures_util::poll!(&mut writer).is_pending());
        assert!(queue.playing());
    }
    assert!(!queue.playing());
}

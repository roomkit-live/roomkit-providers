//! Opus is encoded on the RTP clock. RoomKit consumes mono PCM16.
use super::{
    connection::State,
    lock,
    playback::{FRAME, RATE},
};
use bytes::Bytes;
use opus::{Application, Channels, Decoder, Encoder};
use roomkit::ChannelError;
use rtc::{
    media::Sample,
    media_stream::MediaStreamTrack,
    rtp_transceiver::rtp_sender::{
        RTCRtpCodec, RTCRtpCodecParameters, RTCRtpCodingParameters, RTCRtpEncodingParameters,
        RtpCodecKind,
    },
};
use std::{
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};
use webrtc::media_stream::{
    track_local::static_sample::TrackLocalStaticSample,
    track_remote::{TrackRemote, TrackRemoteEvent},
};

pub(super) fn codec(payload_type: u8) -> RTCRtpCodecParameters {
    RTCRtpCodecParameters {
        rtp_codec: RTCRtpCodec {
            mime_type: "audio/opus".into(),
            clock_rate: RATE,
            channels: 2,
            sdp_fmtp_line: "minptime=10;useinbandfec=1".into(),
            ..Default::default()
        },
        payload_type,
    }
}

pub(super) fn speaker(ssrc: u32, pt: u8) -> Result<Arc<TrackLocalStaticSample>, ChannelError> {
    Ok(Arc::new(TrackLocalStaticSample::new(
        Instant::now(),
        MediaStreamTrack::new(
            "roomkit".into(),
            "voice".into(),
            "RoomKit voice".into(),
            RtpCodecKind::Audio,
            vec![RTCRtpEncodingParameters {
                rtp_coding_parameters: RTCRtpCodingParameters {
                    ssrc: Some(ssrc),
                    ..Default::default()
                },
                active: true,
                codec: codec(pt).rtp_codec,
                ..Default::default()
            }],
        ),
    )?))
}

pub(super) async fn play(
    state: &State,
    track: Arc<TrackLocalStaticSample>,
    ssrc: u32,
    pt: u8,
) -> Result<(), ChannelError> {
    state.connected().await?;
    let mut encoder = Encoder::new(RATE, Channels::Mono, Application::Voip)?;
    let duration = Duration::from_millis(20);
    let mut clock = tokio::time::interval(duration);
    clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut packet = [0; 1200];
    loop {
        clock.tick().await;
        let size = encoder.encode(&state.playback.frame(), &mut packet)?;
        let sample = Sample {
            data: Bytes::copy_from_slice(packet.get(..size).ok_or("invalid Opus size")?),
            duration,
            ..Sample::new(Instant::now())
        };
        track.write_sample(ssrc, pt, &sample, &[]).await?;
    }
}

pub(super) async fn receive(
    state: &State,
    track: Arc<dyn TrackRemote>,
) -> Result<(), ChannelError> {
    let mut decoder = Decoder::new(RATE, Channels::Mono)?;
    let mut pcm = vec![0; FRAME * 6]; // Opus packets can carry up to 120 ms.
    let mut last = None;
    while let Some(event) = track.poll().await {
        #[expect(
            clippy::wildcard_enum_match_arm,
            reason = "track metadata and RTCP do not carry microphone samples"
        )]
        match event {
            TrackRemoteEvent::OnRtpPacket(packet) => {
                let sequence = packet.header.sequence_number;
                if last.is_some_and(|previous| {
                    let step = sequence.wrapping_sub(previous);
                    step == 0 || step >= 0x8000
                }) {
                    continue;
                }
                if packet.payload.is_empty() {
                    continue;
                }
                let Ok(count) = decoder.decode(&packet.payload, &mut pcm, false) else {
                    continue;
                };
                last = Some(sequence);
                if !state.muted.load(Ordering::Acquire) {
                    let binding = lock(&state.binding).clone();
                    if let Some((session, transport)) = binding
                        && let Some(inner) = transport.upgrade()
                    {
                        let data: Bytes = pcm
                            .iter()
                            .take(count)
                            .flat_map(|s| s.to_le_bytes())
                            .collect();
                        for callback in inner.audio.snapshot() {
                            callback(Arc::clone(&session), data.clone()).await?;
                        }
                    }
                }
            }
            TrackRemoteEvent::OnEnded | TrackRemoteEvent::OnError => break,
            _ => {}
        }
    }
    Ok(())
}

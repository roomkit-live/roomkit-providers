//! Exercise the same room and channel lifecycle without opening either device.
use av::Rescale;
use ffmpeg_next as av;
use roomkit::recorder::MediaRecordingResult;
use roomkit::{
    ChannelError,
    model::{ChannelId, Metadata, ParticipantId, RoomId},
    video::{
        OverlayContent, OverlayFilter, SUBTITLE_OVERLAY_ID, VideoBackend, VideoFrame,
        VideoFrameOptions, VideoFuture, VideoOutput, VideoReceivedCallback, VideoSession,
        VideoSessionOptions, VideoSessionState,
    },
    voice::{AudioChunk, VoiceChannelSession},
};
use std::sync::{Arc, OnceLock};

#[derive(Default)]
pub(super) struct Camera(OnceLock<VideoReceivedCallback>);

impl VideoBackend for Camera {
    fn name(&self) -> &'static str {
        "Test camera"
    }
    fn connect<'a>(
        &'a self,
        room: &'a RoomId,
        participant: &'a ParticipantId,
        id: &'a ChannelId,
        _: Option<Metadata>,
    ) -> VideoFuture<'a, Arc<VideoSession>> {
        Box::pin(async move {
            Ok(Arc::new(VideoSession::new(
                "camera".into(),
                room.clone(),
                participant.clone(),
                id.clone(),
                VideoSessionOptions {
                    state: VideoSessionState::Active,
                    ..Default::default()
                },
            )))
        })
    }
    fn on_video_received(&self, callback: VideoReceivedCallback) {
        self.0.get_or_init(|| callback);
    }
    fn disconnect<'a>(&'a self, _: &'a VideoSession) -> VideoFuture<'a> {
        Box::pin(async { Ok(()) })
    }
    fn send_video<'a>(&'a self, _: &'a VideoSession, _: VideoOutput) -> VideoFuture<'a> {
        Box::pin(async { Err("capture only".into()) })
    }
}

impl Camera {
    pub(super) async fn send(
        &self,
        video: &Arc<VideoSession>,
        input: &VoiceChannelSession,
        captions: &OverlayFilter,
    ) -> Result<(), ChannelError> {
        let receive = self.0.get().ok_or("missing camera callback")?;
        let tone: Vec<_> = (0..320)
            .flat_map(|i| if i % 40 < 20 { 4000_i16 } else { -4000_i16 }.to_le_bytes())
            .collect();
        for _ in 0..15 {
            input
                .feed_audio(AudioChunk::new(tone.clone().into()))
                .await?;
        }
        for _ in 0..30 {
            input
                .feed_audio(AudioChunk::new(vec![0; 640].into()))
                .await?;
        }
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while captions.get_overlay(SUBTITLE_OVERLAY_ID).map(|o| o.content)
                != Some(OverlayContent::from("Café"))
            {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await
        .map_err(|_| "no subtitle from microphone audio")?;
        for _ in 0..3 {
            let frame = VideoFrame::new(
                vec![0; 320 * 180 * 3].into(),
                VideoFrameOptions {
                    codec: "raw_rgb24".into(),
                    width: 320,
                    height: 180,
                    keyframe: true,
                    ..Default::default()
                },
            )?;
            receive(Arc::clone(video), frame);
            for _ in 0..2 {
                input
                    .feed_audio(AudioChunk::new(tone.clone().into()))
                    .await?;
            }
        }
        input.finish_input();
        input.wait().await
    }
}

pub(super) fn read_back(
    result: &MediaRecordingResult,
    check_pixels: bool,
) -> Result<(), ChannelError> {
    if result.tracks.len() != 2
        || !["audio", "video"].iter().all(|kind| {
            result
                .tracks
                .iter()
                .any(|t| &t.kind == kind && t.participant_id.as_deref() == Some("local"))
        })
    {
        return Err("expected a microphone and a camera track for one participant".into());
    }
    let mut file = av::format::input(&result.url)?;
    let video = file
        .streams()
        .best(av::media::Type::Video)
        .ok_or("missing video stream")?;
    let audio = file
        .streams()
        .best(av::media::Type::Audio)
        .ok_or("missing audio stream")?;
    if video.parameters().id() != av::codec::Id::H264
        || audio.parameters().id() != av::codec::Id::AAC
    {
        return Err("expected H.264 and AAC".into());
    }
    let video_ms = video.duration().rescale(video.time_base(), (1, 1000));
    let audio_ms = audio.duration().rescale(audio.time_base(), (1, 1000));
    let (vi, ai) = (video.index(), audio.index());
    let mut pictures = av::codec::Context::from_parameters(video.parameters())?
        .decoder()
        .video()?;
    let mut samples = av::codec::Context::from_parameters(audio.parameters())?
        .decoder()
        .audio()?;
    let mut picture = av::frame::Video::empty();
    let mut sound = av::frame::Audio::empty();
    let (mut has_video, mut has_audio) = (false, false);
    for (stream, packet) in file.packets() {
        if stream.index() == vi && !has_video {
            pictures.send_packet(&packet)?;
            has_video = decoded(pictures.receive_frame(&mut picture))?;
        }
        if stream.index() == ai && !has_audio {
            samples.send_packet(&packet)?;
            has_audio = decoded(samples.receive_frame(&mut sound))?;
        }
        if has_video && has_audio {
            if check_pixels {
                let luma = picture
                    .data(0)
                    .chunks(picture.stride(0))
                    .take(180)
                    .flat_map(|row| row.iter().take(320))
                    .filter(|&&y| y > 170)
                    .count();
                if !(30..1500).contains(&luma) {
                    return Err("expected bright caption pixels on a dark frame".into());
                }
                println!("Decoded subtitle pixels on the recorded image.");
            }
            println!(
                "Decoded H.264 {}x{} ({video_ms} ms) and AAC {} Hz ({audio_ms} ms).",
                picture.width(),
                picture.height(),
                sound.rate()
            );
            return Ok(());
        }
    }
    Err("could not decode both recorded streams".into())
}

fn decoded(result: Result<(), av::Error>) -> Result<bool, ChannelError> {
    match result {
        Ok(()) => Ok(true),
        Err(av::Error::Other {
            errno: av::error::EAGAIN,
        }) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

//! Public room feeds, shutdown and decode of the actual container.
#![cfg(test)]
#[path = "media/formats.rs"]
mod formats;
use ffmpeg_next as av;
use roomkit::{
    ChannelError, CreateRoomOptions, RoomKit, RoomKitOptions,
    recorder::{
        FeedOptions, MediaRecorder, MediaRecordingConfig, RecordingTrack, RoomRecorderBinding,
    },
    voice::pipeline::RecordingEncryption,
};
use roomkit_providers_ffmpeg::FfmpegMediaRecorder;
use std::{fs, path::Path, sync::Arc};

fn config(dir: &tempfile::TempDir) -> MediaRecordingConfig {
    MediaRecordingConfig {
        storage: dir.path().to_str().unwrap().into(),
        storage_encrypted_at_rest: true,
        video_fps: 10,
        ..Default::default()
    }
}
fn voice() -> RecordingTrack {
    RecordingTrack {
        id: "mic".into(),
        kind: "audio".into(),
        channel_id: "voice".into(),
        participant_id: Some("one".into()),
        channels: Some(2),
        sample_rate: Some(16000),
        ..Default::default()
    }
}
fn camera(kind: &str, codec: &str) -> RecordingTrack {
    RecordingTrack {
        id: "camera".into(),
        kind: kind.into(),
        channel_id: "camera".into(),
        participant_id: Some("two".into()),
        codec: codec.into(),
        width: Some(68),
        height: Some(36),
        ..Default::default()
    }
}
fn red(codec: &str) -> Vec<u8> {
    let area = 68 * 36;
    match codec {
        "raw_nv12" => [vec![81; area], [90, 240].repeat(area / 4)].concat(),
        "raw_yuv420p" => [vec![81; area], vec![90; area / 4], vec![240; area / 4]].concat(),
        "raw_bgr24" => [0, 0, 255].repeat(area),
        _ => [255, 0, 0].repeat(area),
    }
}
fn read_audio(path: &str) -> Result<Vec<f32>, ChannelError> {
    let mut input = av::format::input(path)?;
    let stream = input.streams().best(av::media::Type::Audio).unwrap();
    assert_eq!(stream.parameters().id(), av::codec::Id::AAC);
    let index = stream.index();
    let mut decoder = av::codec::Context::from_parameters(stream.parameters())?
        .decoder()
        .audio()?;
    assert_eq!(decoder.channels(), 2);
    assert_eq!(decoder.rate(), 16000);
    let mut samples = Vec::new();
    let mut frame = av::frame::Audio::empty();
    for (_, packet) in input.packets().filter(|(s, _)| s.index() == index) {
        decoder.send_packet(&packet)?;
        while decoder.receive_frame(&mut frame).is_ok() {
            samples.extend_from_slice(frame.plane::<f32>(0));
        }
    }
    decoder.send_eof()?;
    while decoder.receive_frame(&mut frame).is_ok() {
        samples.extend_from_slice(frame.plane::<f32>(0));
    }
    Ok(samples)
}
fn red_times(path: &str) -> Result<Vec<i64>, ChannelError> {
    let mut input = av::format::input(path)?;
    let stream = input.streams().best(av::media::Type::Video).unwrap();
    let index = stream.index();
    let clock = stream.time_base();
    let mut decoder = av::codec::Context::from_parameters(stream.parameters())?
        .decoder()
        .video()?;
    let mut times = Vec::new();
    let mut receive = |decoder: &mut av::decoder::Video| {
        let mut frame = av::frame::Video::empty();
        while decoder.receive_frame(&mut frame).is_ok() {
            assert_eq!((frame.width(), frame.height()), (68, 36));
            assert!(frame.data(2)[0] > 205 && frame.data(1)[0] < 110);
            times.push(
                frame.pts().unwrap() * 1000 * i64::from(clock.numerator())
                    / i64::from(clock.denominator()),
            );
        }
    };
    for (_, packet) in input.packets().filter(|(s, _)| s.index() == index) {
        decoder.send_packet(&packet)?;
        receive(&mut decoder);
    }
    decoder.send_eof()?;
    receive(&mut decoder);
    Ok(times)
}

#[tokio::test]
async fn room_feeds_share_a_clock() -> Result<(), ChannelError> {
    let dir = tempfile::tempdir()?;
    let kit = RoomKit::new(RoomKitOptions::default());
    let binding = RoomRecorderBinding::new(Arc::new(FfmpegMediaRecorder::new()), config(&dir));
    let room = kit
        .create_room(CreateRoomOptions {
            recorders: vec![binding],
            ..Default::default()
        })
        .await?;
    let mic = voice();
    let camera = camera("video", "raw_nv12");
    let audio = kit
        .add_room_recording_track(
            &room.id,
            mic.clone(),
            roomkit::AddRoomRecordingTrackOptions::default(),
        )
        .await?
        .unwrap();
    let video = kit
        .add_room_recording_track(
            &room.id,
            camera.clone(),
            roomkit::AddRoomRecordingTrackOptions::default(),
        )
        .await?
        .unwrap();
    let tone = [8000i16, 0, -8000, 0]
        .into_iter()
        .flat_map(i16::to_le_bytes)
        .collect::<Vec<_>>()
        .repeat(800);
    for at in [2100., 2500.] {
        audio.feed(
            &tone,
            FeedOptions {
                timestamp_ms: Some(at),
            },
        )?;
        video.feed(
            &red("raw_nv12"),
            FeedOptions {
                timestamp_ms: Some(at),
            },
        )?;
    }
    audio.close();
    video.close();
    let results = kit
        .stop_room_recording(&room.id, roomkit::StopRoomRecordingOptions::default())
        .await?;
    kit.close().await?;
    assert_eq!(results.len(), 1);
    let result = &results[0];
    assert_eq!(result.tracks, [mic, camera]);
    assert_eq!(result.size_bytes, fs::metadata(&result.url)?.len());
    assert_eq!(av::format::input(&result.url)?.nb_streams(), 2);
    assert_eq!(red_times(&result.url)?, [0, 400]);
    let samples = read_audio(&result.url)?;
    assert!(samples[400..1200].iter().any(|s| s.abs() > 0.05));
    assert!(samples[3200..4800].iter().all(|s| s.abs() < 0.01));
    assert!(samples[6800..7600].iter().any(|s| s.abs() > 0.05));
    Ok(())
}

#[test]
fn red_track_keeps_its_color() -> Result<(), ChannelError> {
    let dir = tempfile::tempdir()?;
    let recorder = FfmpegMediaRecorder::new();
    for kind in ["video", "screen_share"] {
        for codec in ["raw_rgb24", "raw_bgr24", "raw_yuv420p", "raw_nv12"] {
            let handle = recorder.on_recording_start(&config(&dir))?;
            let track = camera(kind, codec);
            recorder.on_track_added(&handle, &track)?;
            for time in [Some(900.), Some(899.), None] {
                recorder.on_data(&handle, &track, &red(codec), time)?;
            }
            let result = recorder.on_recording_stop(&handle)?;
            assert_eq!(result.tracks, [track]);
            assert_eq!(red_times(&result.url)?, [0, 100, 200]);
        }
    }
    Ok(())
}

#[test]
fn stop_preserves_audio_from_an_ended_track() -> Result<(), ChannelError> {
    let dir = tempfile::tempdir()?;
    let recorder = FfmpegMediaRecorder::new();
    for camera in [true, false] {
        let handle = recorder.on_recording_start(&config(&dir))?;
        let track = voice();
        recorder.on_track_added(&handle, &track)?;
        if camera {
            recorder.on_track_added(
                &handle,
                &RecordingTrack::new("empty".into(), "video".into(), "camera".into()),
            )?;
        }
        recorder.on_data(&handle, &track, &vec![0; 12800], Some(0.0))?;
        recorder.on_track_removed(&handle, &track)?;
        recorder.on_track_added(
            &handle,
            &RecordingTrack::new("late".into(), "audio".into(), "voice".into()),
        )?;
        let result = recorder.on_recording_stop(&handle)?;
        assert_eq!(result.tracks, [track]);
        assert!(read_audio(&result.url)?.len() >= 3200);
    }
    Ok(())
}

#[derive(Debug)]
struct Cipher(bool);
impl RecordingEncryption for Cipher {
    fn name(&self) -> &'static str {
        "test"
    }
    fn encrypt_file(&self, path: &str) -> Result<String, ChannelError> {
        if !self.0 {
            return Err("no key".into());
        }
        assert_eq!(av::format::input(path)?.nb_streams(), 1);
        let dst = format!("{path}.enc");
        let mut bytes = fs::read(path)?;
        bytes.reverse();
        fs::write(&dst, bytes)?;
        Ok(dst)
    }
}
#[test]
fn close_encrypts_every_recording() -> Result<(), ChannelError> {
    let dir = tempfile::tempdir()?;
    let recorder = FfmpegMediaRecorder::new();
    let mut cfg = config(&dir);
    cfg.storage_encrypted_at_rest = false;
    assert!(recorder.on_recording_start(&cfg).is_err());
    let mut handles = Vec::new();
    for success in [true, true, false] {
        cfg.encryption = Some(Arc::new(Cipher(success)));
        let handle = recorder.on_recording_start(&cfg)?;
        let track = voice();
        recorder.on_track_added(&handle, &track)?;
        recorder.on_data(&handle, &track, &vec![0; 12800], None)?;
        handles.push(handle);
    }
    recorder.close();
    for h in &handles {
        assert!(!Path::new(&h.path).exists());
    }
    assert_eq!(fs::read_dir(dir.path())?.count(), 2);
    assert_eq!(recorder.on_recording_stop(&handles[0])?.url, "");
    Ok(())
}

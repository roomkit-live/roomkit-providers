//! Exercise session recording through the public provider and read the MP4 back.
#![cfg(test)]

use ffmpeg_next as av;
use roomkit::{
    ChannelError,
    model::{ChannelId, ParticipantId, RoomId},
    video::{
        VideoFrame, VideoFrameOptions, VideoRecorder, VideoRecordingConfig, VideoSession,
        VideoSessionOptions,
    },
    voice::pipeline::RecordingEncryption,
};
use roomkit_providers_ffmpeg::FfmpegVideoRecorder;
use std::{fs, path::Path, sync::Arc};
use tempfile::TempDir;

fn config(dir: &TempDir) -> VideoRecordingConfig {
    VideoRecordingConfig {
        codec: "libx264".into(),
        storage: dir.path().to_str().unwrap().to_owned(),
        ..Default::default()
    }
}

fn session(id: &str) -> VideoSession {
    VideoSession::new(
        id.into(),
        RoomId::new("room").unwrap(),
        ParticipantId::new("person").unwrap(),
        ChannelId::new("video").unwrap(),
        VideoSessionOptions::default(),
    )
}

fn frame(width: u32, height: u32) -> VideoFrame {
    VideoFrame::new(
        [190, 28, 20].repeat((width * height) as usize).into(),
        VideoFrameOptions {
            codec: "raw_rgb24".into(),
            width,
            height,
            ..Default::default()
        },
    )
    .unwrap()
}

fn check_mp4(path: &Path, width: u32, height: u32, count: usize) -> Result<(), ChannelError> {
    check_mp4_pixels(path, width, height, count, |image| {
        assert!(image.data(2)[0] > 170, "expected red chroma");
    })
}

fn check_mp4_pixels(
    path: &Path,
    width: u32,
    height: u32,
    count: usize,
    check: impl Fn(&av::frame::Video),
) -> Result<(), ChannelError> {
    let mut input = av::format::input(path)?;
    assert_eq!(input.nb_streams(), 1);
    let stream = input.stream(0).unwrap();
    assert_eq!(stream.parameters().id(), av::codec::Id::H264);
    assert_eq!(stream.avg_frame_rate(), av::Rational(15, 1));
    let clock = stream.time_base();
    assert_eq!(
        stream.duration() * i64::from(clock.numerator()) * 15,
        i64::try_from(count)? * i64::from(clock.denominator())
    );
    let mut decoder = av::codec::context::Context::from_parameters(stream.parameters())?
        .decoder()
        .video()?;
    assert_eq!((decoder.width(), decoder.height()), (width, height));
    let mut times = Vec::new();
    let mut drain = |decoder: &mut av::decoder::Video| {
        let mut image = av::frame::Video::empty();
        while decoder.receive_frame(&mut image).is_ok() {
            times.push(image.pts().unwrap());
            check(&image);
        }
    };
    for (_, packet) in input.packets() {
        decoder.send_packet(&packet)?;
        drain(&mut decoder);
    }
    decoder.send_eof()?;
    drain(&mut decoder);
    assert_eq!(times.len(), count);
    assert_eq!(times[0], 0);
    assert!(times.windows(2).all(|w| w[0] < w[1]));
    Ok(())
}

#[test]
fn stop_drains_the_encoder_and_preserves_the_first_raw_size() -> Result<(), ChannelError> {
    let dir = TempDir::new()?;
    let recorder = FfmpegVideoRecorder::new();
    let config = VideoRecordingConfig {
        format: "mp4v".into(),
        storage_encrypted_at_rest: true,
        ..config(&dir)
    };
    let handle = recorder.start(&session("cam/../a"), &config)?;
    assert_eq!(
        Path::new(&handle.path).parent().unwrap(),
        dir.path().canonicalize()?
    );
    assert_eq!(Path::new(&handle.path).extension().unwrap(), "mp4");
    let mut encoded = frame(64, 48);
    encoded.codec = "h264".into();
    recorder.tap_frame(&handle, &encoded)?;
    for width in [68, 68, 72, 72, 68] {
        recorder.tap_frame(&handle, &frame(width, 36))?;
    }
    let result = recorder.stop(&handle)?;
    assert_eq!(result.url, handle.path);
    assert_eq!(result.id, handle.id);
    assert_eq!(result.format, "mp4");
    assert_eq!(result.metadata["encryption"], "storage");
    assert_eq!(result.frame_count, 5);
    assert_eq!(result.size_bytes, fs::metadata(&result.url)?.len());
    recorder.tap_frame(&handle, &frame(32, 16))?;
    assert_eq!(recorder.stop(&handle)?.url, "");
    check_mp4(Path::new(&result.url), 68, 36, 5)
}

#[test]
fn empty_or_encoded_only_session_has_no_file() -> Result<(), ChannelError> {
    let dir = TempDir::new()?;
    let recorder = FfmpegVideoRecorder::default();
    let h = recorder.start(&session("silent"), &config(&dir))?;
    let mut encoded = frame(64, 48);
    encoded.codec = "vp8".into();
    recorder.tap_frame(&h, &encoded)?;
    let result = recorder.stop(&h)?;
    assert_eq!(result.frame_count, 0);
    assert_eq!(result.size_bytes, 0);
    assert_eq!(result.url, h.path);
    assert!(!Path::new(&h.path).exists());
    Ok(())
}

#[test]
fn a_file_created_before_the_first_frame_is_never_claimed() -> Result<(), ChannelError> {
    let dir = TempDir::new()?;
    let recorder = FfmpegVideoRecorder::new();
    let cfg = VideoRecordingConfig {
        encryption: Some(Arc::new(TestCipher)),
        ..config(&dir)
    };
    let handle = recorder.start(&session("camera"), &cfg)?;
    fs::write(&handle.path, b"existing")?;
    assert!(recorder.tap_frame(&handle, &frame(68, 36)).is_err());
    assert_eq!(recorder.stop(&handle)?.url, "");
    assert_eq!(fs::read(&handle.path)?, b"existing");
    Ok(())
}

#[test]
fn rejects_invalid_settings_before_opening_a_stream() -> Result<(), ChannelError> {
    let dir = TempDir::new()?;
    let recorder = FfmpegVideoRecorder::default();
    for cfg in [
        VideoRecordingConfig {
            storage: "s3://recordings".into(),
            ..config(&dir)
        },
        VideoRecordingConfig {
            storage: dir.path().join("a/../out").display().to_string(),
            ..config(&dir)
        },
        VideoRecordingConfig {
            format: "mp4/../../bad".into(),
            ..config(&dir)
        },
        VideoRecordingConfig {
            fps: f64::NAN,
            ..config(&dir)
        },
        VideoRecordingConfig {
            fps: 0.,
            ..config(&dir)
        },
        VideoRecordingConfig {
            codec: "not-an-encoder".into(),
            ..config(&dir)
        },
        VideoRecordingConfig {
            codec: "bad\0codec".into(),
            ..config(&dir)
        },
    ] {
        assert!(recorder.start(&session("test"), &cfg).is_err());
    }
    assert_eq!(fs::read_dir(dir.path())?.count(), 0);
    Ok(())
}

#[derive(Debug)]
struct TestCipher;
impl RecordingEncryption for TestCipher {
    fn name(&self) -> &'static str {
        "test"
    }
    fn encrypt_file(&self, path: &str) -> Result<String, ChannelError> {
        if Path::new(path)
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("fail")
        {
            return Err("no key".into());
        }
        let data = fs::read(path)?;
        assert!(data.windows(4).any(|b| b == b"moov"), "missing trailer");
        let target = format!("{path}.enc");
        fs::write(&target, b"sealed")?;
        fs::remove_file(path)?;
        Ok(target)
    }
}

#[test]
fn stop_and_close_apply_the_cipher_to_each_session() -> Result<(), ChannelError> {
    let dir = TempDir::new()?;
    let recorder = FfmpegVideoRecorder::default();
    let cfg = VideoRecordingConfig {
        encryption: Some(Arc::new(TestCipher)),
        storage_encrypted_at_rest: true,
        ..config(&dir)
    };
    let stopped = recorder.start(&session("stop"), &cfg)?;
    let failure = recorder.start(&session("fail"), &cfg)?;
    let open = recorder.start(&session("open"), &cfg)?;
    for h in [&stopped, &failure, &open] {
        recorder.tap_frame(h, &frame(68, 36))?;
    }
    let result = recorder.stop(&stopped)?;
    assert_eq!(result.url, format!("{}.enc", stopped.path));
    assert_eq!(result.size_bytes, 6);
    assert_eq!(result.metadata["encryption"], "test");
    let rejected = recorder.stop(&failure)?;
    assert!(rejected.url.is_empty() && rejected.metadata.is_empty());
    recorder.close()?;
    recorder.close()?;
    assert!(Path::new(&format!("{}.enc", open.path)).is_file());
    for h in [&stopped, &failure, &open] {
        assert!(!Path::new(&h.path).exists());
    }
    assert_eq!(fs::read_dir(dir.path())?.count(), 2);
    Ok(())
}

#[test]
fn simultaneous_sessions_keep_all_four_pixel_layouts() -> Result<(), ChannelError> {
    let dir = TempDir::new()?;
    let recorder = FfmpegVideoRecorder::new();
    let cfg = config(&dir);
    let area = 68 * 36;
    let mut handles = Vec::new();
    for (codec, pixels) in [
        ("raw_rgb24", [255, 0, 0].repeat(area)),
        ("raw_bgr24", [0, 0, 255].repeat(area)),
        (
            "raw_yuv420p",
            [vec![81; area], vec![90; area / 4], vec![240; area / 4]].concat(),
        ),
        (
            "raw_nv12",
            [vec![81; area], [90, 240].repeat(area / 4)].concat(),
        ),
    ] {
        let handle = recorder.start(&session(&format!("same-session-key-{codec}")), &cfg)?;
        assert!(handle.path.contains(&handle.id));
        let mut f = frame(68, 36);
        f.codec = codec.into();
        f.data = pixels.into();
        recorder.tap_frame(&handle, &f)?;
        handles.push(handle);
    }
    recorder.close()?;
    assert_eq!(fs::read_dir(dir.path())?.count(), 4);
    for h in handles {
        check_mp4(Path::new(&h.path), 68, 36, 1)?;
    }
    Ok(())
}

#[test]
fn auto_records_with_or_without_a_gpu() -> Result<(), ChannelError> {
    let dir = TempDir::new()?;
    let recorder = FfmpegVideoRecorder::new();
    let cfg = VideoRecordingConfig {
        storage: dir.path().display().to_string(),
        ..Default::default()
    };
    let h = recorder.start(&session("auto"), &cfg)?;
    for _ in 0..15 {
        recorder.tap_frame(&h, &frame(320, 240))?;
    }
    let result = recorder.stop(&h)?;
    assert_eq!(result.frame_count, 15);
    check_mp4(Path::new(&h.path), 320, 240, 15)
}

#[path = "recording/channel.rs"]
mod channel;

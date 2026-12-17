//! Public video stages exercised with generated images and Python access units.
#![cfg(test)]

use bytes::Bytes;
use roomkit::{
    ChannelError,
    video::{
        VideoDecoderProvider, VideoEncoderProvider, VideoFrame, VideoFrameOptions, VideoPipeline,
        VideoPipelineConfig, VideoResizerProvider,
    },
};
use roomkit_providers_ffmpeg::{
    FfmpegVideoDecoder, FfmpegVideoEncoder, FfmpegVideoEncoderOptions, FfmpegVideoResizer,
};
use serde_json::Value;
use std::sync::Arc;

fn python() -> Value {
    serde_json::from_str(include_str!("fixtures/python_video.json")).unwrap()
}

fn frame(data: Vec<u8>, codec: &str, width: u32, height: u32) -> VideoFrame {
    VideoFrame::new(
        data.into(),
        VideoFrameOptions {
            codec: codec.into(),
            width,
            height,
            timestamp_ms: Some(125.0),
            keyframe: true,
            sequence: 7,
            metadata: [("source".into(), "camera".into())].into_iter().collect(),
        },
    )
    .unwrap()
}

fn packet(codec: &str, index: usize) -> VideoFrame {
    let fixture = python();
    let units = &fixture[codec];
    let encoded = if codec == "h264" {
        &units[index]
    } else {
        units
    };
    let hex = encoded.as_str().unwrap();
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(hex.get(i..i + 2).unwrap(), 16).unwrap())
        .collect();
    // Dimensions on the wire are advisory. Use the actual decoded dimensions.
    let mut f = frame(bytes, codec, 640, 480);
    f.keyframe = index == 0;
    f
}

fn solid(codec: &str, area: usize) -> Vec<u8> {
    match codec {
        "raw_yuv420p" => [vec![80; area], vec![90; area / 4], vec![180; area / 4]].concat(),
        "raw_nv12" => [vec![80; area], [90, 180].repeat(area / 4)].concat(),
        _ => [80, 90, 180].repeat(area),
    }
}

#[test]
fn scales_the_four_python_pixel_layouts_without_padding() -> Result<(), ChannelError> {
    let scaler = FfmpegVideoResizer::new(34, 18, true)?;
    for expected in python()["resized"].as_array().unwrap() {
        let codec = expected["codec"].as_str().unwrap();
        let input = frame(solid(codec, 68 * 36), codec, 68, 36);
        let out = scaler.resize(&input)?;
        assert_eq!(expected["width"], out.width);
        assert_eq!(expected["height"], out.height);
        assert_eq!(expected["size"], out.data.len());
        assert_eq!(out.data, solid(codec, 34 * 18));
        assert_eq!(out.codec, codec);
        assert_eq!(out.sequence, 7);
        assert_eq!(out.timestamp_ms, Some(125.0));
        assert_eq!(out.metadata["resizer"], scaler.name());
        assert_eq!(out.metadata["source"], "camera");
        assert!(!input.metadata.contains_key("resizer"));
    }
    Ok(())
}

#[test]
fn decoded_camera_frames_reach_the_roomkit_resizer() -> Result<(), ChannelError> {
    let pipeline = VideoPipeline::new(VideoPipelineConfig {
        decoder: Some(Arc::new(FfmpegVideoDecoder::default())),
        resizer: Some(Arc::new(FfmpegVideoResizer::new(64, 64, true)?)),
        ..Default::default()
    });
    for codec in ["h264", "vp8", "vp9", "av1"] {
        let out = pipeline
            .process_inbound("front", packet(codec, 0))
            .unwrap_or_else(|| panic!("no {codec} frame"));
        assert_eq!((out.width, out.height), (64, 48));
        assert_eq!(out.data.len(), 64 * 48 * 3);
        assert_eq!(out.codec, "raw_rgb24");
        assert_eq!(out.sequence, 7);
        assert_eq!(out.timestamp_ms, Some(125.0));
        assert!(out.keyframe);
        assert_eq!(out.metadata["source"], "camera");
        assert_eq!(out.metadata["decoder"], "FfmpegVideoDecoder");
        assert_eq!(out.metadata["resizer"], "FfmpegVideoResizer");
        assert!(out.data[0] > 150 && out.data[1] < 50 && out.data[2] < 40);
    }
    Ok(())
}

#[test]
fn keyframe_gates_are_per_session_and_codec() -> Result<(), ChannelError> {
    let decoder = FfmpegVideoDecoder::default();
    let first = packet("h264", 0);
    let delta = packet("h264", 1);
    assert!(decoder.decode_for_session("a", &first)?.is_some());
    assert!(decoder.decode_for_session("b", &delta)?.is_none());
    assert!(decoder.decode(&delta)?.is_none());
    assert!(decoder.decode_for_session("b", &first)?.is_some());
    let mut vp8 = packet("vp8", 0);
    vp8.keyframe = false;
    assert!(decoder.decode_for_session("a", &vp8)?.is_none());
    decoder.reset_session("b");
    assert!(decoder.decode_for_session("a", &delta)?.is_some());
    assert!(decoder.decode_for_session("b", &delta)?.is_none());
    let mut damaged = first.clone();
    damaged.data = Bytes::new();
    assert!(decoder.decode_for_session("a", &damaged)?.is_none());
    assert!(
        decoder
            .decode_for_session("a", &packet("h264", 2))?
            .is_none()
    );
    assert!(decoder.decode_for_session("a", &first)?.is_some());
    decoder.close()?;
    assert!(decoder.decode_for_session("a", &delta)?.is_none());
    Ok(())
}

#[test]
fn raw_outputs_have_the_declared_pixel_order() -> Result<(), ChannelError> {
    for format in ["rgb24", "bgr24", "nv12", "yuv420p"] {
        let decoder = FfmpegVideoDecoder::new(format)?;
        let out = decoder.decode(&packet("h264", 0))?.unwrap();
        assert_eq!(out.codec, format!("raw_{format}"));
        assert_eq!((out.width, out.height), (128, 96));
        assert_eq!(
            out.data.len(),
            if format.ends_with("24") {
                128 * 96 * 3
            } else {
                128 * 96 * 3 / 2
            }
        );
        if format == "rgb24" {
            assert!(out.data[0] > 150);
        }
        if format == "bgr24" {
            assert!(out.data[2] > 150);
        }
        assert_eq!(decoder.decode(&out)?.unwrap(), out);
    }
    Ok(())
}

fn access_unit(units: &[Bytes]) -> Vec<u8> {
    let mut out = Vec::new();
    for nal in units {
        assert!(!nal.is_empty() && !nal.starts_with(&[0, 0, 1]) && !nal.starts_with(&[0, 0, 0, 1]));
        out.extend([0, 0, 0, 1]);
        out.extend(nal);
    }
    out
}

#[test]
fn encoder_preserves_red_in_each_pixel_layout() -> Result<(), ChannelError> {
    let area = 68 * 36;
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
        let encoder = FfmpegVideoEncoder::default();
        let units = encoder.encode(&frame(pixels, codec, 68, 36))?;
        let packet = frame(access_unit(&units), "h264", 68, 36);
        let result = FfmpegVideoDecoder::default().decode(&packet)?.unwrap();
        assert_eq!((result.width, result.height), (68, 36));
        for rgb in result.data.as_chunks::<3>().0 {
            assert!(
                rgb[0] > 230 && rgb[1] < 20 && rgb[2] < 20,
                "{codec}: {rgb:?}"
            );
        }
    }
    Ok(())
}

#[test]
fn outbound_nals_round_trip_after_flush_reset_and_size_change() -> Result<(), ChannelError> {
    let encoder = FfmpegVideoEncoder::new(FfmpegVideoEncoderOptions::default())?;
    let decoder = FfmpegVideoDecoder::default();
    assert_eq!(encoder.flush()?, Vec::<Bytes>::new());
    for (index, width) in [68, 68, 68, 72, 72].into_iter().enumerate() {
        let source = frame(
            [30, 180, 50].repeat(width as usize * 36),
            "raw_rgb24",
            width,
            36,
        );
        let units = encoder.encode(&source)?;
        if index != 1 {
            for kind in [7, 8, 5] {
                assert!(units.iter().any(|n| n[0] & 31 == kind));
            }
        }
        let mut access = frame(access_unit(&units), "h264", width, 36);
        access.keyframe = index != 1;
        let out = decoder.decode(&access)?.unwrap();
        assert_eq!((out.width, out.height), (width, 36));
        assert!(out.data[1] > 150 && out.data[0] < 50);
        if index == 1 {
            assert_eq!(encoder.flush()?, Vec::<Bytes>::new());
            assert_eq!(encoder.flush()?, Vec::<Bytes>::new());
        }
        if index == 3 {
            encoder.reset();
        }
    }
    encoder.close()?;
    Ok(())
}

#[test]
fn bad_inputs_and_passthroughs() -> Result<(), ChannelError> {
    assert!(FfmpegVideoDecoder::new("jpeg").is_err());
    assert!(FfmpegVideoResizer::new(0, 8, true).is_err());
    assert!(
        FfmpegVideoEncoder::new(FfmpegVideoEncoderOptions {
            fps: 0,
            ..Default::default()
        })
        .is_err()
    );
    let encoder = FfmpegVideoEncoder::default();
    let scaler = FfmpegVideoResizer::new(32, 32, false)?;
    let input = packet("h264", 0);
    assert_eq!(encoder.encode(&input)?, vec![input.data.clone()]);
    assert_eq!(scaler.resize(&input)?, input);
    let mut raw = frame(vec![0; 64 * 48 * 3], "raw_rgb24", 64, 48);
    assert_eq!(FfmpegVideoResizer::default().resize(&raw)?, raw);
    let exact = scaler.resize(&raw)?;
    assert_eq!((exact.width, exact.height), (32, 32));
    raw.data = Bytes::from_static(&[0]);
    assert!(encoder.encode(&raw).is_err());
    assert_eq!(scaler.resize(&raw)?, raw);
    Ok(())
}

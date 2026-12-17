use super::*;
use roomkit::video::{VideoPipeline, VideoPipelineConfig};
use std::sync::Arc;

fn sample(sequence: u64) -> VideoFrame {
    VideoFrame {
        width: 96,
        height: 64,
        data: (0..96 * 64)
            .flat_map(|i| {
                if i % 2 == 0 {
                    [245, 245, 245]
                } else {
                    [8, 8, 8]
                }
            })
            .collect::<Vec<u8>>()
            .into(),
        timestamp_ms: Some(42.0),
        ..frame(sequence)
    }
}

fn simulated() -> OnnxObjectDetectorFilter {
    let mut filter = OnnxObjectDetectorFilter::with_engine(
        ObjectDetectorConfig::yolo26("local"),
        Box::new(|frame, _| match frame.sequence {
            0 | 5 => Ok(vec![Hit {
                label: "face".into(),
                pixels: [20, 16, 44, 48],
                confidence: 0.9,
                track_id: None,
            }]),
            2 => Err("inference error".into()),
            _ => Ok(vec![]),
        }),
    );
    filter.blur_faces = true;
    filter
}

#[test]
fn a_failed_face_analysis_must_not_send_the_original_frame() {
    let filter = simulated();
    let pipeline = VideoPipeline::new(VideoPipelineConfig {
        filters: vec![Arc::new(filter)],
        ..Default::default()
    });
    let input = sample(2);
    let output = pipeline.process_inbound("a", input.clone()).unwrap();
    assert_eq!(output.sequence, input.sequence);
    assert_eq!(output.timestamp_ms, input.timestamp_ms);
    assert_eq!(output.data.len(), input.data.len());
    assert!(
        output.data.iter().all(|pixel| *pixel == 0),
        "the unmodified frame escaped"
    );
}

fn assert_redacted(input: &VideoFrame, output: &VideoFrame) {
    assert_eq!(output.sequence, input.sequence);
    assert_eq!(output.data.len(), input.data.len());
    let center = 3 * (32 * 96 + 30);
    assert!(
        output.data[center..center + 12]
            .iter()
            .all(|&value| (85..170).contains(&value))
    );
    assert_eq!(input.data[..96 * 3], output.data[..96 * 3]);
    assert_eq!(
        input.data[center + 120..center + 126],
        output.data[center + 120..center + 126]
    );
}

#[test]
fn temporary_misses_hold_only_the_mask_without_inventing_detections() {
    let filter = simulated();
    let mut a = context("a");
    let mut b = context("b");
    for seq in [0, 1, 2, 3, 4, 5] {
        a.events.clear();
        let src = sample(seq);
        let output = filter.filter(&src, &mut a).unwrap();
        match seq {
            0 | 5 => {
                assert_redacted(&src, &output);
                assert_eq!(a.events.len(), 1);
                assert_eq!(a.events[0].kind, "object");
                assert_eq!(a.metadata["detections"][0]["label"], "face");
                assert!(a.metadata["detections"][0].get("track_id").is_none());
            }
            1 | 3 => {
                assert_redacted(&src, &output);
                assert_eq!(a.metadata["detections"], json!([]));
                assert!(a.events.is_empty());
                assert_eq!(filter.filter(&src, &mut b).unwrap(), src);
            }
            2 => assert!(output.data.iter().all(|&v| v == 0)),
            _ => assert_eq!(output, src),
        }
    }
    filter.reset_session("a");
    assert_eq!(filter.filter(&sample(1), &mut a).unwrap(), sample(1));
}

#[test]
fn blur_rejects_sampling_and_masks_unusable_inputs() {
    let mut cfg = YuNetConfig::new("missing.onnx");
    cfg.every_n_frames = 2;
    cfg.blur_faces = true;
    assert!(
        OnnxObjectDetectorFilter::yunet(cfg)
            .unwrap_err()
            .to_string()
            .contains("every frame")
    );
    let filter = simulated();
    let mut ctx = context("camera");
    let mut bad = sample(0);
    bad.codec = "h264".into();
    let protected = filter.filter(&bad, &mut ctx).unwrap();
    assert_eq!(protected.codec, "raw_rgb24");
    assert!(protected.data.iter().all(|&v| v == 0));
    bad.width = u32::MAX;
    assert_eq!(filter.filter(&bad, &mut ctx).unwrap().data.len(), 3);
    filter.close().unwrap();
    assert!(
        filter
            .filter(&sample(0), &mut ctx)
            .unwrap()
            .data
            .iter()
            .all(|&v| v == 0)
    );
}

#[test]
fn only_the_blur_mode_masks_a_failure() {
    let mut detector = simulated();
    detector.blur_faces = false;
    let mut ctx = context("camera");
    assert_eq!(detector.filter(&sample(0), &mut ctx).unwrap(), sample(0));
    assert!(detector.filter(&sample(2), &mut ctx).is_err());
}

#[test]
fn blur_clips_masks_at_the_edges_and_keeps_track_numbers() {
    let mut filter = OnnxObjectDetectorFilter::with_engine(
        ObjectDetectorConfig::yolo26("local"),
        Box::new(|_, _| {
            Ok([[0, 0, 18, 16], [78, 48, 96, 64]]
                .map(|pixels| Hit {
                    label: "face".into(),
                    pixels,
                    confidence: 0.9,
                    track_id: None,
                })
                .into())
        }),
    )
    .with_tracking();
    filter.blur_faces = true;
    let mut ctx = context("camera");
    let input = sample(0);
    let output = filter.filter(&input, &mut ctx).unwrap();
    assert_eq!(ctx.metadata["detections"][0]["track_id"], 1);
    assert_eq!(ctx.metadata["detections"][1]["track_id"], 2);
    assert_ne!(input.data[0], output.data[0]);
    assert_ne!(input.data.last(), output.data.last());
    let center = input.data.len() / 2;
    assert_eq!(
        output.data[center..center + 96],
        input.data[center..center + 96]
    );
    ctx.events.clear();
    filter.filter(&sample(1), &mut ctx).unwrap();
    assert!(ctx.events.is_empty());
}

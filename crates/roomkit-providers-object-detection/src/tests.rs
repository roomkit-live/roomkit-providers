use super::*;
use roomkit::video::VideoFrameOptions;

mod faces;
mod tracking;

fn frame(sequence: u64) -> VideoFrame {
    VideoFrame::new(
        vec![255, 0, 0, 0, 0, 255, 0, 255, 0, 0, 0, 0].into(),
        VideoFrameOptions {
            sequence,
            codec: "raw_rgb24".into(),
            width: 2,
            height: 2,
            ..Default::default()
        },
    )
    .unwrap()
}

fn context(id: &str) -> FilterContext {
    FilterContext {
        session_id: id.into(),
        ..Default::default()
    }
}

#[test]
fn color_planes_and_sparse_coco_ids() {
    let data = inference::prepare(&frame(1), 2).unwrap();
    assert_eq!(data, [1., 0., 0., 0., 0., 0., 1., 0., 0., 1., 0., 0.]);
    let mut yolo = ObjectDetectorConfig::yolo26("local");
    let rf = ObjectDetectorConfig::rf_detr_nano("local");
    for (cfg, id, count) in [(&yolo, 0, 80), (&rf, 1, 91)] {
        let mut scores = vec![-10.; count];
        scores[id] = 2.;
        let hits = inference::decode(cfg, (100, 50), &[0.5, 0.25, 1.5, 0.5], &scores).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].label, "person");
        assert_eq!(hits[0].pixels, [0, 0, 100, 25]);
        assert!((hits[0].confidence - 0.880_797).abs() < 1e-6);
    }
    yolo.classes = Some(HashSet::from(["cup".to_owned()]));
    let mut scores = [0.; 80];
    scores[0] = 10.;
    assert!(
        inference::decode(&yolo, (100, 50), &[0.5; 4], &scores)
            .unwrap()
            .is_empty()
    );
    assert!(inference::decode(&rf, (100, 50), &[0.5; 4], &[0.; 80]).is_err());
    assert!(inference::decode(&rf, (100, 50), &[0.5; 4], &[f32::NAN; 91]).is_err());
}

#[test]
fn sampling_errors_and_resets_are_per_session() {
    let mut config = ObjectDetectorConfig::yolo26("local");
    config.every_n_frames = 2;
    config.draw_boxes = true;
    let detector = OnnxObjectDetectorFilter::with_engine(
        config,
        Box::new(|frame, _| match frame.sequence {
            2 => panic!("the second frame should be cached"),
            3 => Err("inference failed".into()),
            6 => Ok(vec![]),
            _ => Ok(vec![Hit {
                label: "person".into(),
                confidence: 0.8,
                pixels: [0, 0, 2, 2],
                track_id: None,
            }]),
        }),
    );
    let mut a = context("a");
    let first = frame(1);
    let drawn = detector.filter(&first, &mut a).unwrap();
    assert_ne!(drawn.data, first.data);
    assert_eq!(drawn.sequence, first.sequence);
    assert_eq!(a.events.len(), 1);
    a.events.clear();
    let mut b = context("b");
    detector.filter(&first, &mut b).unwrap();
    assert_eq!(b.events.len(), 1);
    detector.reset_session("b");
    assert_eq!(detector.filter(&frame(2), &mut a).unwrap().data, drawn.data);
    assert_eq!(a.metadata["detections"][0]["label"], "person");
    assert!(a.metadata["detections"][0].get("track_id").is_none());
    assert!(detector.filter(&frame(3), &mut a).is_err());
    detector.filter(&frame(4), &mut a).unwrap();
    assert!(a.events.is_empty());
    detector.filter(&frame(5), &mut a).unwrap();
    detector.filter(&frame(6), &mut a).unwrap();
    assert!(a.labels_detected.is_empty());
    detector.filter(&frame(7), &mut a).unwrap();
    detector.filter(&frame(8), &mut a).unwrap();
    assert_eq!(a.events.len(), 1);
    assert_eq!(a.events[0].data.as_ref().unwrap().frame_sequence, 8);
    detector.filter(&first, &mut b).unwrap();
    assert_eq!(b.events.len(), 2);
    detector.reset();
    detector.filter(&first, &mut a).unwrap();
    assert_eq!(a.events.len(), 2);
    detector.close().unwrap();
    assert!(detector.filter(&first, &mut a).is_err());
}

#[test]
fn reject_invalid_settings_and_malformed_pixels() {
    let mut cfg = ObjectDetectorConfig::yolo26("local");
    cfg.confidence = f64::NAN;
    assert!(cfg.validate().is_err());
    cfg.confidence = 0.5;
    cfg.every_n_frames = 0;
    assert!(cfg.validate().is_err());
    cfg.every_n_frames = 1;
    let detector =
        OnnxObjectDetectorFilter::with_engine(cfg, Box::new(|_, _| panic!("unexpected inference")));
    let mut bad = frame(1);
    bad.width = u32::MAX;
    assert!(detector.filter(&bad, &mut context("a")).is_err());
    bad.width = 2;
    bad.codec = "h264".into();
    assert!(detector.filter(&bad, &mut context("a")).is_err());
}

#[test]
#[ignore = "needs local ONNX Community exports and a bus photo with people"]
fn local_exports_report_once_and_rearm() -> Result<(), ChannelError> {
    let image = image::open(std::env::var("BUS_JPEG")?)?.into_rgb8();
    let options = VideoFrameOptions {
        width: image.width(),
        height: image.height(),
        codec: "raw_rgb24".into(),
        ..Default::default()
    };
    let mut photo = VideoFrame::new(image.into_raw().into(), options)?;
    let empty = VideoFrame {
        data: vec![0; photo.data.len()].into(),
        ..photo.clone()
    };
    for cfg in [
        ObjectDetectorConfig::yolo26(std::env::var("YOLO26_ONNX")?),
        ObjectDetectorConfig::rf_detr_nano(std::env::var("RF_DETR_ONNX")?),
    ] {
        let detector = OnnxObjectDetectorFilter::new(cfg)?;
        let mut ctx = context("photo");
        for seq in 1..=2 {
            photo.sequence = seq;
            assert_eq!(detector.filter(&photo, &mut ctx)?, photo);
            assert!(ctx.labels_detected.contains("person") && ctx.labels_detected.contains("bus"));
            assert_eq!(ctx.events.len(), ctx.labels_detected.len());
        }
        ctx.events.clear();
        detector.filter(&empty, &mut ctx)?;
        assert!(ctx.labels_detected.is_empty());
        photo.sequence = 4;
        detector.filter(&photo, &mut ctx)?;
        assert_eq!(ctx.events.len(), ctx.labels_detected.len());
        assert!(ctx.events.iter().any(|e| {
            e.data
                .as_ref()
                .is_some_and(|d| d.labels == ["person"] && d.frame_sequence == 4)
        }));
    }
    Ok(())
}

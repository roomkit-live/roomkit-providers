use super::*;

fn person(left: u32) -> Hit {
    Hit {
        label: "person".into(),
        confidence: 0.9,
        pixels: [left, 0, left + 30, 28],
        track_id: None,
    }
}

fn observations(
    detector: &OnnxObjectDetectorFilter,
    ctx: &mut FilterContext,
    seq: u64,
) -> Vec<u64> {
    ctx.events.clear();
    let mut input = frame(seq);
    input.data = vec![0; 100 * 30 * 3].into();
    input.width = 100;
    input.height = 30;
    detector.filter(&input, ctx).unwrap();
    ctx.metadata["detections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|hit| hit["track_id"].as_u64().unwrap())
        .collect()
}

#[test]
fn numbers_follow_motion_across_a_crossing_and_ignore_detection_order() {
    let detector = OnnxObjectDetectorFilter::with_engine(
        ObjectDetectorConfig::yolo26("local"),
        Box::new(|f, _| {
            Ok(match f.sequence {
                0 => vec![person(0)],
                1 => vec![person(60), person(12)],
                3 => vec![person(35), person(37)],
                _ => vec![person(24), person(48)],
            })
        }),
    )
    .with_tracking();
    let mut a = context("a");
    assert_eq!(observations(&detector, &mut a, 0), [1]);
    assert_eq!(a.events.len(), 2);
    assert_eq!(a.events[0].kind, "object");
    assert_eq!(a.events[1].kind, "object_track");
    assert_eq!(observations(&detector, &mut a, 1), [2, 1]);
    assert_eq!(a.events.len(), 1);
    let event = a.events[0].data.as_ref().unwrap();
    assert_eq!(event.kind, "object_track");
    assert_eq!(event.metadata["track_id"], 2);
    assert_eq!(event.metadata["box"], json!([60, 0, 90, 28]));
    assert_eq!(event.frame_sequence, 1);
    assert_eq!(event.labels, ["person"]);
    assert!((event.confidence - 0.9).abs() < f64::EPSILON);
    assert_eq!(observations(&detector, &mut a, 2), [1, 2]);
    assert_eq!(observations(&detector, &mut a, 3), [1, 2]);
    assert_eq!(observations(&detector, &mut a, 4), [2, 1]);
    assert!(a.events.is_empty());
}

#[test]
fn only_successful_analyses_age_tracks_and_each_session_resets_alone() {
    let mut config = ObjectDetectorConfig::yolo26("local");
    config.every_n_frames = 2;
    let detector = OnnxObjectDetectorFilter::with_engine(
        config,
        Box::new(|f, _| match f.sequence {
            0 | 7 | 15 | 17 => Ok(vec![person(0)]),
            2 | 5 | 9 | 11 | 13 => Ok(vec![]),
            4 => Err("bad inference".into()),
            _ => panic!("unexpected analysis"),
        }),
    )
    .with_tracking();
    let mut a = context("a");
    let mut b = context("b");
    assert_eq!(observations(&detector, &mut a, 0), [1]);
    assert_eq!(observations(&detector, &mut a, 1), [1]);
    assert!(a.events.is_empty());
    assert_eq!(observations(&detector, &mut a, 2), Vec::<u64>::new());
    assert_eq!(observations(&detector, &mut a, 3), Vec::<u64>::new());
    assert!(detector.filter(&frame(4), &mut a).is_err());
    assert_eq!(observations(&detector, &mut a, 5), Vec::<u64>::new());
    assert_eq!(observations(&detector, &mut a, 6), Vec::<u64>::new());
    assert_eq!(observations(&detector, &mut a, 7), [1]);
    assert_eq!(a.events.len(), 1);
    assert_eq!(a.events[0].kind, "object");
    assert_eq!(observations(&detector, &mut a, 8), [1]);
    for seq in 9..=14 {
        assert_eq!(observations(&detector, &mut a, seq), Vec::<u64>::new());
    }
    assert_eq!(observations(&detector, &mut a, 15), [2]);
    assert_eq!(observations(&detector, &mut a, 16), [2]);
    assert_eq!(observations(&detector, &mut b, 0), [1]);
    detector.reset_session("b");
    assert_eq!(observations(&detector, &mut b, 0), [1]);
    assert_eq!(observations(&detector, &mut a, 17), [2]);
    detector.reset();
    assert_eq!(observations(&detector, &mut a, 0), [1]);
}

#[test]
fn labels_and_relative_positions_survive_size_changes_without_reusing_ids() {
    let detector = OnnxObjectDetectorFilter::with_engine(
        ObjectDetectorConfig::yolo26("local"),
        Box::new(|frame, _| {
            let w = frame.width;
            let h = frame.height;
            let mut same_position = Hit {
                pixels: [0, 0, w / 2, h],
                ..person(0)
            };
            if frame.sequence == 2 {
                same_position.label = "cup".into();
            }
            let other = Hit {
                pixels: [w / 2, 0, w, h],
                ..person(0)
            };
            Ok(vec![same_position, other])
        }),
    )
    .with_tracking();
    let mut ctx = context("camera");
    assert_eq!(observations(&detector, &mut ctx, 1), [1, 2]);
    assert_eq!(ctx.events.iter().filter(|e| e.kind == "object").count(), 1);
    assert_eq!(
        ctx.events
            .iter()
            .filter(|e| e.kind == "object_track")
            .count(),
        2
    );
    assert_eq!(observations(&detector, &mut ctx, 2), [3, 2]);
    ctx.events.clear();
    detector.filter(&frame(3), &mut ctx).unwrap();
    assert_eq!(ctx.metadata["detections"][0]["track_id"], 1);
    assert_eq!(ctx.metadata["detections"][1]["track_id"], 2);
    assert!(ctx.events.is_empty());
}

#[test]
fn a_new_box_far_from_the_existing_one_gets_a_new_id() {
    let detector = OnnxObjectDetectorFilter::with_engine(
        ObjectDetectorConfig::yolo26("local"),
        Box::new(|frame, _| Ok(vec![person(if frame.sequence == 0 { 0 } else { 70 })])),
    )
    .with_tracking();
    let mut ctx = context("camera");
    assert_eq!(observations(&detector, &mut ctx, 0), [1]);
    assert_eq!(observations(&detector, &mut ctx, 1), [2]);
    assert_eq!(ctx.events.len(), 1);
    assert_eq!(ctx.events[0].kind, "object_track");
}

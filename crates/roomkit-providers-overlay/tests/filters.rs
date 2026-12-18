//! Verify filter ordering, isolation and frame attributes through the public API.
#![cfg(test)]

use roomkit::{
    ChannelError,
    video::{
        FilterContext, VideoFilterProvider, VideoFrame, VideoFrameOptions, VideoPipeline,
        VideoPipelineConfig, VisionResult,
    },
};
use roomkit_providers_overlay::{
    CensorVideoFilter, CensorVideoFilterOptions, WatermarkFilter, WatermarkFilterOptions,
};
use serde_json::json;
use std::{collections::HashSet, sync::Arc};

fn frame() -> VideoFrame {
    VideoFrame::new(
        vec![255; 320 * 160 * 3].into(),
        VideoFrameOptions {
            width: 320,
            height: 160,
            codec: "raw_rgb24".into(),
            sequence: 42,
            timestamp_ms: Some(16.5),
            keyframe: true,
            metadata: [("source".into(), json!("camera"))].into_iter().collect(),
        },
    )
    .unwrap()
}

fn censor(grace_frames: u32) -> CensorVideoFilter {
    CensorVideoFilter::new(
        HashSet::from(["Person".to_owned()]),
        CensorVideoFilterOptions {
            grace_frames,
            ..Default::default()
        },
    )
}

#[test]
fn a_watermark_on_black_and_a_second_unmasked_camera() -> Result<(), ChannelError> {
    let mark = WatermarkFilter::new(WatermarkFilterOptions {
        position: "top-left".into(),
        text: "TEST".into(),
        bg_color: Some([255, 0, 0]),
        ..Default::default()
    })?;
    let pipeline = VideoPipeline::new(VideoPipelineConfig {
        filters: vec![Arc::new(censor(0)), Arc::new(mark)],
        ..Default::default()
    });
    let mut blocked = VisionResult::new(String::new());
    blocked.labels.push("PERSON".into());
    pipeline.update_filter_context("a", &blocked);
    let original = frame();
    for (id, rgb) in [("a", [0; 3]), ("b", [255; 3])] {
        let image = pipeline.process_inbound(id, original.clone()).unwrap();
        assert_eq!(
            VideoFrame {
                data: original.data.clone(),
                ..image.clone()
            },
            original
        );
        let offset = 3 * (8 * 320 + 8);
        assert_eq!(&image.data[offset..offset + 3], &[255, 0, 0]);
        assert!(image.data.ends_with(&rgb));
    }
    pipeline.close()
}

#[test]
fn grace_is_counted_only_on_the_affected_stream() {
    let pipeline = VideoPipeline::new(VideoPipelineConfig {
        filters: vec![Arc::new(censor(2))],
        ..Default::default()
    });
    let mut match_found = VisionResult::new(String::new());
    match_found.labels.push("pERson".into());
    let clear = VisionResult::new(String::new());
    let original = frame();
    let read = |id| pipeline.process_inbound(id, original.clone()).unwrap();
    for id in ["a", "b"] {
        pipeline.update_filter_context(id, &match_found);
        assert!(read(id).data.iter().all(|&x| x == 0));
        pipeline.update_filter_context(id, &clear);
    }
    pipeline.reset("b");
    assert_eq!(read("b"), original);
    for _ in 0..2 {
        assert!(read("a").data.iter().all(|&x| x == 0));
        assert_eq!(read("b"), original);
    }
    assert_eq!(read("a"), original);
}

#[test]
fn a_new_match_rearms_grace_and_close_discards_it() -> Result<(), ChannelError> {
    let filter = censor(1);
    let mut ctx = FilterContext::default();
    let mut image = frame();
    image.codec = "h264".into();
    image.data = vec![1, 2, 3].into();
    for _ in 0..2 {
        ctx.labels_detected.insert("person".into());
        let out = filter.filter(&image, &mut ctx)?;
        assert!(ctx.censoring);
        assert_eq!(out.codec, "raw_rgb24");
        assert_eq!(out.data.len(), 320 * 160 * 3);
        assert_eq!(out.metadata, image.metadata);
        ctx.labels_detected.clear();
        assert_eq!(filter.filter(&image, &mut ctx)?, out);
    }
    ctx.labels_detected.insert("person".into());
    filter.filter(&image, &mut ctx)?;
    filter.close()?;
    ctx.labels_detected.clear();
    assert_eq!(filter.filter(&image, &mut ctx)?, image);
    assert!(!ctx.censoring);
    Ok(())
}

#[test]
fn malformed_dimensions_do_not_forward_blocked_pixels() -> Result<(), ChannelError> {
    let mut bad = frame();
    bad.width = u32::MAX;
    bad.height = u32::MAX;
    let mut ctx = FilterContext {
        labels_detected: HashSet::from(["person".into()]),
        ..Default::default()
    };
    let out = censor(0).filter(&bad, &mut ctx)?;
    assert_eq!((out.width, out.height), (1, 1));
    assert_eq!(out.data.as_ref(), [0; 3]);
    Ok(())
}

#[test]
fn a_transparent_mark_tracks_the_sequence_and_skips_other_codecs() -> Result<(), ChannelError> {
    let mark = WatermarkFilter::new(WatermarkFilterOptions {
        text: "{frame}".into(),
        color: [255, 0, 0],
        bg_color: None,
        ..Default::default()
    })?;
    let mut ctx = FilterContext::default();
    let mut image = frame();
    let out = mark.filter(&image, &mut ctx)?;
    assert!(out.data.as_chunks::<3>().0.iter().any(|p| p[1] < 100));
    assert_eq!(
        out.data.as_chunks::<3>().0.iter().map(|p| p[0]).min(),
        Some(255)
    );
    image.sequence += 1;
    assert_ne!(mark.filter(&image, &mut ctx)?.data, out.data);
    for codec in ["h264", "raw_nv12", "raw_yuv420p", "raw_bgr24"] {
        image.codec = codec.into();
        assert_eq!(mark.filter(&image, &mut ctx)?, image);
    }
    Ok(())
}

#[test]
fn all_supported_positions_are_anchored_and_invalid_ones_rejected() -> Result<(), ChannelError> {
    for (name, anchor) in [
        ("top-left", (8, 8)),
        ("top-right", (311, 8)),
        ("bottom-left", (8, 151)),
        ("bottom-right", (311, 151)),
        ("center", (160, 80)),
    ] {
        let mark = WatermarkFilter::new(WatermarkFilterOptions {
            position: name.into(),
            color: [0; 3],
            ..Default::default()
        })?;
        let out = mark.filter(&frame(), &mut FilterContext::default())?;
        let index = 3 * (anchor.0 + 320 * anchor.1);
        assert_eq!(&out.data[index..index + 3], &[0; 3], "{name}");
        assert!(out.data.starts_with(&[255; 3]));
    }
    assert!(
        WatermarkFilter::new(WatermarkFilterOptions {
            position: "edge".into(),
            ..Default::default()
        })
        .is_err()
    );
    Ok(())
}

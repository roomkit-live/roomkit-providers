//! Verify the actual pixels exposed to other filters.
use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use roomkit::{
    ChannelError,
    video::{
        FilterContext, Overlay, OverlayContent, OverlayFilter, OverlayPosition, OverlayRenderer,
        VideoFilterProvider, VideoFrame, VideoFrameOptions,
    },
};
use roomkit_providers_overlay::{ImageOverlayRenderer, RichOverlayRenderer, TextOverlayRenderer};
use serde_json::json;
use std::{io::Cursor, sync::Arc};

fn picture(format: ImageFormat) -> Result<Overlay, ChannelError> {
    let img = RgbaImage::from_fn(2, 1, |x, _| {
        if x == 0 {
            Rgba([255, 0, 0, 255])
        } else {
            Rgba([0, 255, 0, 128])
        }
    });
    let mut data = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(img).write_to(&mut data, format)?;
    Ok(Overlay {
        id: "photo".into(),
        overlay_type: "image".into(),
        position: OverlayPosition::Custom,
        content: OverlayContent::Image(data.into_inner().into()),
        ..Default::default()
    })
}

#[test]
fn clip_and_blend_rgba_at_a_negative_offset() -> Result<(), ChannelError> {
    let layer = Overlay {
        x: -1,
        opacity: 0.5,
        ..picture(ImageFormat::Png)?
    };
    let mut pixels = [0; 6];
    let renderer = ImageOverlayRenderer::new();
    renderer.render(&mut pixels, &layer, 2, 1)?;
    assert_eq!(pixels, [0, 64, 0, 0, 0, 0]);
    assert!(renderer.render(&mut pixels, &layer, 2, 2).is_err());
    Ok(())
}

#[test]
fn jpeg_scales_and_rejects_oversized_targets() -> Result<(), ChannelError> {
    let mut layer = picture(ImageFormat::Jpeg)?;
    layer.style.insert("height".into(), json!(3));
    let mut pixels = [0; 54];
    let renderer = ImageOverlayRenderer::new();
    renderer.render(&mut pixels, &layer, 6, 3)?;
    assert!(
        pixels
            .as_chunks::<3>()
            .0
            .iter()
            .all(|pixel| *pixel != [0; 3])
    );
    layer.style.insert("width".into(), json!(9000));
    assert!(renderer.render(&mut pixels, &layer, 6, 3).is_err());
    layer.content = OverlayContent::Image("broken".into());
    let before = pixels;
    renderer.render(&mut pixels, &layer, 6, 3)?;
    assert_eq!(before, pixels);
    Ok(())
}

#[test]
fn replacing_same_version_and_sharing_a_renderer_do_not_reuse_stale_pixels()
-> Result<(), ChannelError> {
    let text = Arc::new(TextOverlayRenderer::new()?);
    let first = OverlayFilter::new(vec![Arc::<TextOverlayRenderer>::clone(&text)]);
    let other = OverlayFilter::new(vec![text]);
    let frame = VideoFrame::new(
        vec![0; 320 * 100 * 3].into(),
        VideoFrameOptions {
            codec: "raw_rgb24".into(),
            width: 320,
            height: 100,
            ..Default::default()
        },
    )?;
    let view = |filter: &OverlayFilter| {
        filter
            .filter(&frame, &mut FilterContext::default())
            .map(|image| image.data)
    };
    first.add_overlay(Overlay::new("label".into(), "Cafe".into()));
    let plain = view(&first)?;
    first.add_overlay(Overlay::new("label".into(), "Café".into()));
    let accent = view(&first)?;
    assert!(accent.iter().any(|x| *x > 200));
    assert_ne!(accent, plain);
    other.add_overlay(Overlay::new("label".into(), "two\nlines".into()));
    assert_ne!(view(&other)?, accent);
    assert_eq!(view(&first)?, accent);
    first.reset();
    assert_eq!(view(&first)?, frame.data);
    Ok(())
}

#[test]
fn rich_text_and_tables_use_the_configured_rgb_colors() -> Result<(), ChannelError> {
    let rich = RichOverlayRenderer::new()?;
    let mut layer = Overlay {
        id: "panel".into(),
        position: OverlayPosition::Custom,
        overlay_type: "rich".into(),
        content: json!({"headers":["City","Total"],"rows":[["London",10]]})
            .to_string()
            .into(),
        ..Default::default()
    };
    layer
        .style
        .insert("table_header_bg".into(), json!([255, 0, 0]));
    let mut pixels = vec![0; 400 * 100 * 3];
    rich.render(&mut pixels, &layer, 400, 100)?;
    assert!(pixels.starts_with(&[220, 0, 0]));
    layer.content = "Heading\nDetails".into();
    layer.style.insert("color".into(), json!([0, 0, 255]));
    pixels.fill(0);
    rich.render(&mut pixels, &layer, 400, 100)?;
    assert!(
        pixels
            .as_chunks::<3>()
            .0
            .iter()
            .any(|pixel| matches!(pixel, [0, 0, 201..=255]))
    );
    Ok(())
}

#[test]
fn captions_reflow_at_the_actual_camera_width() -> Result<(), ChannelError> {
    let renderer = TextOverlayRenderer::new()?;
    let layer = Overlay::new(
        roomkit::video::SUBTITLE_OVERLAY_ID.into(),
        "A long caption that needs a second line".into(),
    );
    for (w, lines) in [(800_usize, 1), (220, 2)] {
        let mut pixels = vec![0; w * 140 * 3];
        renderer.render(&mut pixels, &layer, u32::try_from(w)?, 140)?;
        let mut rows = pixels.chunks_exact(w * 3);
        let top = rows
            .position(|row| row.iter().any(|x| *x > 140))
            .ok_or("blank caption")?;
        assert_eq!(top < 88, lines > 1);
    }
    Ok(())
}

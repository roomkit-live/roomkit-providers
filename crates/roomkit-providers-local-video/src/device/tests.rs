use super::*;
use image::{ExtendedColorType, codecs::jpeg::JpegEncoder};
use nokhwa::utils::Resolution;

#[test]
fn unsupported_sizes_use_the_nearest_complete_mode() {
    let small = CameraFormat::new_from(320, 240, FrameFormat::YUYV, 30);
    let large = CameraFormat::new_from(640, 480, FrameFormat::MJPEG, 15);
    let wanted = LocalVideoOptions {
        width: 600,
        height: 460,
        ..Default::default()
    };
    assert_eq!(closest(vec![small, large], wanted), Some(large));
    assert!(closest(vec![], wanted).is_none());
}

#[test]
fn an_abandoned_open_never_prompts_for_permission() {
    let prompt = || panic!("prompted for an abandoned camera");
    assert!(wait_for_permission(prompt, &|| true).is_err());
}

#[test]
fn apple_negotiation_accepts_a_single_native_format() {
    let native = CameraFormat::new_from(640, 480, FrameFormat::NV12, 30);
    let other = CameraFormat::new_from(1280, 720, FrameFormat::NV12, 30);
    for (modes, expected) in [(vec![other, native], native), (vec![other], other)] {
        let selected = apple_requests(LocalVideoOptions::default())
            .into_iter()
            .find_map(|request| RequestedFormat::new::<RgbFormat>(request).fulfill(&modes));
        assert_eq!(selected, Some(expected));
    }
}

#[test]
fn raw_bgr_is_converted_to_rgb() {
    let buffer = Buffer::new(
        Resolution::new(2, 1),
        &[1, 2, 3, 4, 5, 6],
        FrameFormat::RAWBGR,
    );
    assert_eq!(decode(&buffer).unwrap().data, [3, 2, 1, 6, 5, 4]);
}

#[test]
fn jpeg_frames_keep_their_color_and_must_match_the_mode() {
    let mut bytes = Vec::new();
    JpegEncoder::new(&mut bytes)
        .encode(&[255, 0, 0], 1, 1, ExtendedColorType::Rgb8)
        .unwrap();
    let valid = Buffer::new(Resolution::new(1, 1), &bytes, FrameFormat::MJPEG);
    let wrong = Buffer::new(Resolution::new(2, 1), &bytes, FrameFormat::MJPEG);
    let rgb = decode(&valid).unwrap();
    assert!(matches!(rgb.data.as_slice(), [240..=255, 0..=15, 0..=15]));
    assert!(decode(&wrong).is_err());
}

#[test]
fn yuyv_uses_the_frame_size_without_the_driver_page_padding() {
    // A 320x240 camera can return a 38-page mapping for 37.5 pages of pixels.
    let bytes = vec![128; 155_648];
    let size = Resolution::new(320, 240);
    let padded = Buffer::new(size, &bytes, FrameFormat::YUYV);
    assert_eq!(decode(&padded).unwrap().data.len(), 320 * 240 * 3);
    let short = Buffer::new(size, &bytes[..153_596], FrameFormat::YUYV);
    assert!(decode(&short).is_err());
}

//! Dynamic `YuNet` ONNX export from `OpenCV` Zoo.
mod decode;

use super::{ChannelError, ObjectDetectorConfig, OnnxObjectDetectorFilter, VideoFrame, inference};
use image::{RgbImage, imageops};
use ort::{session::Session, value::Tensor};
use std::path::PathBuf;

/// Local face detection on RGB frames. Processing runs on the CPU.
#[derive(Debug, Clone)]
pub struct YuNetConfig {
    /// Path to the dynamic May 2026 ONNX export.
    pub model_path: PathBuf,
    /// Minimum face score, inclusive. Defaults to 0.65.
    pub confidence: f64,
    /// Analyze every Nth frame. Face blur requires 1 (the default).
    pub every_n_frames: u32,
    /// Draw the detected face boxes after any blur.
    pub draw_boxes: bool,
    /// Blur the face regions in the returned frames. Disabled by default.
    /// Missed detections can expose a face. This does not guarantee anonymity.
    pub blur_faces: bool,
    /// CPU inference workers. Defaults to two.
    pub num_threads: usize,
}

impl YuNetConfig {
    /// Select a local model. Loading never downloads weights.
    pub fn new(model_path: impl Into<PathBuf>) -> Self {
        Self {
            model_path: model_path.into(),
            confidence: 0.65,
            every_n_frames: 1,
            draw_boxes: false,
            blur_faces: false,
            num_threads: 2,
        }
    }
}

impl OnnxObjectDetectorFilter {
    /// Report the `face` label through the ordinary category and tracking hooks.
    /// With blur enabled, a processing error yields black pixels. A successful
    /// observation retains masks for up to two missed analyses per camera.
    ///
    /// # Errors
    /// Invalid sampling or confidence, unreadable weights or incompatible export.
    pub fn yunet(options: YuNetConfig) -> Result<Self, ChannelError> {
        if options.blur_faces && options.every_n_frames != 1 {
            return Err("face blur requires analysis of every frame".into());
        }
        let config = ObjectDetectorConfig {
            model_path: options.model_path,
            side: 640,
            labels: vec![Some("face".into())],
            classes: None,
            confidence: options.confidence,
            every_n_frames: options.every_n_frames,
            draw_boxes: options.draw_boxes,
            num_threads: options.num_threads,
        };
        config.validate()?;
        let mut session = inference::open(&config)?;
        if !matches!(session.inputs(), [input] if input.name() == "input") {
            return Err("expected the dynamic YuNet export with one input named input".into());
        }
        // Test a non-square size before opening the camera. The older fixed
        // export cannot accept the padded dimensions of arbitrary webcams.
        Input::blank(96, 64).run(&mut session, config.confidence)?;
        let mut filter = Self::with_engine(
            config,
            Box::new(move |frame, cfg| {
                Input::prepare(frame, cfg.side)?.run(&mut session, cfg.confidence)
            }),
        );
        filter.blur_faces = options.blur_faces;
        Ok(filter)
    }
}

struct Input {
    pixels: Vec<f32>,
    width: u32,
    height: u32,
    source: (u32, u32),
}

impl Input {
    fn blank(width: u32, height: u32) -> Self {
        Self {
            pixels: vec![
                0.;
                (width.next_multiple_of(32) * height.next_multiple_of(32) * 3) as usize
            ],
            width,
            height,
            source: (width, height),
        }
    }

    fn prepare(frame: &VideoFrame, max_side: u32) -> Result<Self, ChannelError> {
        let rgb = image::ImageBuffer::<image::Rgb<u8>, _>::from_raw(
            frame.width,
            frame.height,
            frame.data.as_ref(),
        )
        .ok_or("invalid RGB input")?;
        let longest = frame.width.max(frame.height);
        let scaled: RgbImage;
        let (width, height, bytes) = if longest > max_side {
            let fitted = |n: u32| {
                u32::try_from(u64::from(n) * u64::from(max_side) / u64::from(longest))
                    .unwrap_or(max_side)
                    .max(1)
            };
            scaled = imageops::resize(
                &rgb,
                fitted(frame.width),
                fitted(frame.height),
                imageops::FilterType::Triangle,
            );
            (scaled.width(), scaled.height(), scaled.as_raw().as_slice())
        } else {
            (frame.width, frame.height, frame.data.as_ref())
        };
        let mut input = Self::blank(width, height);
        input.source = (frame.width, frame.height);
        let stride = width.next_multiple_of(32) as usize;
        let plane_len = stride * height.next_multiple_of(32) as usize;
        // BGR in [0,255], with zero padding on the right and bottom only.
        for (channel, plane) in [2, 1, 0]
            .into_iter()
            .zip(input.pixels.chunks_exact_mut(plane_len))
        {
            for (src, dst) in bytes
                .chunks_exact(width as usize * 3)
                .zip(plane.chunks_exact_mut(stride))
            {
                for (sample, out) in src.iter().skip(channel).step_by(3).zip(dst) {
                    *out = f32::from(*sample);
                }
            }
        }
        Ok(input)
    }

    fn run(self, session: &mut Session, confidence: f64) -> Result<Vec<super::Hit>, ChannelError> {
        let padded = (
            self.width.next_multiple_of(32),
            self.height.next_multiple_of(32),
        );
        let tensor =
            Tensor::from_array(([1, 3, padded.1 as usize, padded.0 as usize], self.pixels))?;
        let output = session.run(ort::inputs!["input"=>tensor])?;
        decode::faces(
            &output,
            padded,
            (self.width, self.height),
            self.source,
            confidence,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use roomkit::video::VideoFrameOptions;

    #[test]
    fn color_and_padding_match_the_dynamic_export() {
        let frame = VideoFrame::new(
            vec![10, 20, 30, 40, 50, 60].into(),
            VideoFrameOptions {
                codec: "raw_rgb24".into(),
                width: 2,
                height: 1,
                ..Default::default()
            },
        )
        .unwrap();
        let input = Input::prepare(&frame, 640).unwrap();
        assert_eq!(input.pixels.len(), 3 * 32 * 32);
        for (row, expected) in
            input
                .pixels
                .as_chunks::<1024>()
                .0
                .iter()
                .zip([[30., 60.], [20., 50.], [10., 40.]])
        {
            assert_eq!(&row[..2], &expected);
            assert!(row[2..].iter().all(|&v| v == 0.));
        }
    }
}

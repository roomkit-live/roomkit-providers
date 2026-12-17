use super::{ChannelError, Detect, Hit, ObjectDetectorConfig, VideoFrame};
use image::{ImageBuffer, Rgb, imageops};
use ort::{session::Session, value::Tensor};
// Use the same native CPU runtime as the other local audio and video stages.
use sherpa_onnx_sys as _;

pub(super) fn open(config: &ObjectDetectorConfig) -> Result<Session, ChannelError> {
    let environment = roomkit_providers_ort::environment()?;
    let session = Session::builder(&environment)?
        .with_intra_threads(config.num_threads)
        .map_err(|e| e.to_string())?
        .with_inter_threads(1)
        .map_err(|e| e.to_string())?
        .commit_from_file(&config.model_path)?;
    Ok(session)
}

pub(super) fn load(config: &ObjectDetectorConfig) -> Result<Detect, ChannelError> {
    let mut session = open(config)?;
    // A filter failure at capture time is recoverable. Check the export here
    // so a wrong file or class layout fails visibly before the preview starts.
    if !matches!(session.inputs(), [input] if input.name() == "pixel_values") {
        return Err("expected an ONNX Community detector with one pixel_values input".into());
    }
    let side = config.side as usize;
    run(&mut session, config, vec![0.0; 3 * side * side], (1, 1))?;
    Ok(Box::new(move |frame, cfg| {
        let data = prepare(frame, cfg.side)?;
        run(&mut session, cfg, data, (frame.width, frame.height))
    }))
}

pub(super) fn prepare(frame: &VideoFrame, side: u32) -> Result<Vec<f32>, ChannelError> {
    let rgb = ImageBuffer::<Rgb<u8>, _>::from_raw(frame.width, frame.height, frame.data.as_ref())
        .ok_or("incomplete RGB frame")?;
    let image = imageops::resize(&rgb, side, side, imageops::FilterType::Triangle);
    let mut data = Vec::with_capacity(image.as_raw().len());
    for plane in 0..3 {
        data.extend(
            image
                .as_raw()
                .iter()
                .skip(plane)
                .step_by(3)
                .map(|&v| f32::from(v) / 255.0),
        );
    }
    Ok(data)
}

fn run(
    session: &mut Session,
    cfg: &ObjectDetectorConfig,
    data: Vec<f32>,
    dimensions: (u32, u32),
) -> Result<Vec<Hit>, ChannelError> {
    let side = cfg.side as usize;
    let input = Tensor::from_array(([1, 3, side, side], data))?;
    let outputs = session.run(ort::inputs!["pixel_values" => input])?;
    let (boxes_shape, coords) = outputs
        .get("pred_boxes")
        .ok_or("missing pred_boxes")?
        .try_extract_tensor::<f32>()?;
    let (logits_shape, logits) = outputs
        .get("logits")
        .ok_or("missing logits")?
        .try_extract_tensor::<f32>()?;
    let ([1, rows, 4], [1, queries, columns]) = (&**boxes_shape, &**logits_shape) else {
        return Err("expected pred_boxes [1,N,4] and logits [1,N,C]".into());
    };
    if rows != queries || usize::try_from(*columns)? != cfg.labels.len() {
        return Err(
            "detector output does not match the number of queries or configured classes".into(),
        );
    }
    decode(cfg, dimensions, coords, logits)
}

pub(super) fn decode(
    cfg: &ObjectDetectorConfig,
    dimensions: (u32, u32),
    coords: &[f32],
    logits: &[f32],
) -> Result<Vec<Hit>, ChannelError> {
    let (boxes, tail) = coords.as_chunks::<4>();
    if !tail.is_empty()
        || boxes.len().checked_mul(cfg.labels.len()) != Some(logits.len())
        || !coords.iter().chain(logits).all(|v| v.is_finite())
    {
        return Err("invalid detector output values".into());
    }
    let mut hits = Vec::new();
    for (&[x, y, w, h], scores) in boxes.iter().zip(logits.chunks_exact(cfg.labels.len())) {
        if w < 0.0 || h < 0.0 {
            return Err("negative detector box size".into());
        }
        let Some((id, &score)) = scores.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)) else {
            continue;
        };
        let confidence = 1.0 / (1.0 + (-f64::from(score)).exp());
        let Some(Some(label)) = cfg.labels.get(id) else {
            continue;
        };
        if confidence < cfg.confidence
            || cfg.classes.as_ref().is_some_and(|set| !set.contains(label))
        {
            continue;
        }
        let [left, right] = edges(x, w, dimensions.0);
        let [top, bottom] = edges(y, h, dimensions.1);
        if left < right && top < bottom {
            hits.push(Hit {
                label: label.clone(),
                confidence,
                pixels: [left, top, right, bottom],
                track_id: None,
            });
        }
    }
    Ok(hits)
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "rounded edges are clamped to the unsigned image dimensions"
)]
fn edges(center: f32, span: f32, dimension: u32) -> [u32; 2] {
    let half = f64::from(span) / 2.0;
    let mid = f64::from(center);
    [mid - half, mid + half].map(|v| (v.clamp(0.0, 1.0) * f64::from(dimension)).round() as u32)
}

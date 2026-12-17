use crate::{ChannelError, Hit};
use ort::session::SessionOutputs;

pub(super) fn faces(
    outputs: &SessionOutputs<'_>,
    padded: (u32, u32),
    resized: (u32, u32),
    original: (u32, u32),
    threshold: f64,
) -> Result<Vec<Hit>, ChannelError> {
    let mut hits = Vec::new();
    for stride in [8, 16, 32] {
        let cols = padded.0 / stride;
        let rows = cols * (padded.1 / stride);
        let classes = values(outputs, &format!("cls_{stride}"), rows, 1)?;
        let objects = values(outputs, &format!("obj_{stride}"), rows, 1)?;
        let boxes = values(outputs, &format!("bbox_{stride}"), rows, 4)?;
        for (index, ((&class, &object), &bbox)) in
            (0..rows).zip(classes.iter().zip(objects).zip(boxes.as_chunks::<4>().0))
        {
            let confidence =
                (f64::from(class.clamp(0., 1.)) * f64::from(object.clamp(0., 1.))).sqrt();
            if confidence < threshold {
                continue;
            }
            let [x, y, w, h] = bbox;
            let [left, right] = edges(index % cols, x, w, stride, resized.0, original.0)?;
            let [top, bottom] = edges(index / cols, y, h, stride, resized.1, original.1)?;
            if left < right && top < bottom {
                hits.push(Hit {
                    label: "face".into(),
                    confidence,
                    pixels: [left, top, right, bottom],
                    track_id: None,
                });
            }
        }
    }
    Ok(suppress(hits))
}

fn values<'a>(
    outputs: &'a SessionOutputs<'_>,
    name: &str,
    rows: u32,
    columns: u32,
) -> Result<&'a [f32], ChannelError> {
    let (shape, values) = outputs
        .get(name)
        .ok_or_else(|| format!("missing YuNet output {name}"))?
        .try_extract_tensor::<f32>()?;
    if **shape != [1, i64::from(rows), i64::from(columns)] || values.iter().any(|v| !v.is_finite())
    {
        return Err(format!("invalid YuNet output {name}").into());
    }
    Ok(values)
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "finite pixel edges are rounded and clipped to the source image"
)]
fn edges(
    cell: u32,
    offset: f32,
    log_size: f32,
    stride: u32,
    resized: u32,
    original: u32,
) -> Result<[u32; 2], ChannelError> {
    let scale = f64::from(stride) * f64::from(original) / f64::from(resized);
    let center = (f64::from(cell) + f64::from(offset)) * scale;
    let radius = f64::from(log_size).exp() * scale * 0.5;
    if !radius.is_finite() {
        return Err("invalid YuNet face extent".into());
    }
    Ok([(center - radius).floor(), (center + radius).ceil()]
        .map(|v| v.clamp(0., f64::from(original)) as u32))
}

// Many nearby proposals refer to the same face across scales. Suppress
// duplicates before assigning IDs or publishing observations.
fn suppress(mut hits: Vec<Hit>) -> Vec<Hit> {
    hits.sort_by(|a, b| b.confidence.total_cmp(&a.confidence));
    let mut kept = Vec::<Hit>::new();
    for hit in hits {
        if !kept.iter().any(|best| overlaps(hit.pixels, best.pixels)) {
            kept.push(hit);
        }
    }
    kept
}

fn overlaps([left, top, right, bottom]: [u32; 4], [x1, y1, x2, y2]: [u32; 4]) -> bool {
    let area = |w: u32, h: u32| f64::from(w) * f64::from(h);
    let intersection = area(
        right.min(x2).saturating_sub(left.max(x1)),
        bottom.min(y2).saturating_sub(top.max(y1)),
    );
    intersection > 0.3 * (area(right - left, bottom - top) + area(x2 - x1, y2 - y1) - intersection)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_reverse_scaling_and_discard_padding() {
        assert_eq!(edges(5, 0.5, 0., 8, 100, 200).unwrap(), [80, 96]);
        assert_eq!(edges(0, 0., 0., 8, 100, 200).unwrap(), [0, 8]);
        assert_eq!(edges(14, 0., 0., 8, 100, 200).unwrap(), [200, 200]);
        assert!(edges(1, 0., f32::MAX, 8, 100, 200).is_err());
    }

    #[test]
    fn duplicate_proposals_share_one_face() {
        let face = |x, confidence| Hit {
            label: "face".into(),
            confidence,
            pixels: [x, 8, x + 20, 40],
            track_id: None,
        };
        let hits = suppress(vec![face(1, 0.7), face(52, 0.8), face(2, 0.9)]);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].pixels, [2, 8, 22, 40]);
        assert_eq!(hits[1].pixels, [52, 8, 72, 40]);
    }
}

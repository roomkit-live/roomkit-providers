use image::RgbaImage;
use roomkit::{
    ChannelError,
    video::{Overlay, OverlayPosition},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
};

pub(super) struct Patch {
    pub pixels: RgbaImage,
    pub padding: u32,
}
type Entries = HashMap<String, (Overlay, (u32, u32), Arc<Patch>)>;

#[derive(Default)]
pub(super) struct Cache(Mutex<Entries>);
impl std::fmt::Debug for Cache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cache").finish_non_exhaustive()
    }
}
impl Cache {
    fn entries(&self) -> std::sync::MutexGuard<'_, Entries> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub(super) fn get(
        &self,
        layer: &Overlay,
        frame: (u32, u32),
        build: impl FnOnce() -> Result<Option<Patch>, ChannelError>,
    ) -> Result<Option<Arc<Patch>>, ChannelError> {
        // An ID and version can be reused after replacement, or in another filter.
        if let Some((previous, size, patch)) = self.entries().get(&layer.id)
            && *size == frame
            && previous == layer
        {
            return Ok(Some(Arc::clone(patch)));
        }
        let Some(patch) = build()? else {
            return Ok(None);
        };
        let patch = Arc::new(patch);
        self.entries()
            .insert(layer.id.clone(), (layer.clone(), frame, Arc::clone(&patch)));
        Ok(Some(patch))
    }
    pub(super) fn remove(&self, id: &str) {
        self.entries().remove(id);
    }
    pub(super) fn clear(&self) {
        self.entries().clear();
    }
}

pub(super) const MAX_SIDE: u32 = 8192;
pub(super) fn dimensions(w: u32, h: u32) -> Result<(), ChannelError> {
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || w * h > 16_777_216 {
        return Err("invalid or oversized overlay dimensions".into());
    }
    Ok(())
}

pub(super) fn size(layer: &Overlay, key: &str, default: u32) -> Result<u32, ChannelError> {
    let Some(value) = layer.style.get(key).filter(|v| !v.is_null()) else {
        return Ok(default);
    };
    value
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v <= MAX_SIDE)
        .ok_or_else(|| format!("invalid overlay {key}").into())
}

impl Patch {
    fn origin(&self, layer: &Overlay, width: u32, height: u32) -> (i64, i64) {
        use OverlayPosition::{
            BottomCenter, BottomLeft, BottomRight, Center, CenterLeft, CenterRight, Custom,
            TopCenter, TopLeft, TopRight,
        };
        let dx = i64::from(width) - i64::from(self.pixels.width());
        let dy = i64::from(height) - i64::from(self.pixels.height());
        let pad = i64::from(self.padding);
        let x = match layer.position {
            TopLeft | CenterLeft | BottomLeft => pad,
            TopCenter | Center | BottomCenter => dx / 2,
            TopRight | CenterRight | BottomRight => dx - pad,
            Custom => return (layer.x.into(), layer.y.into()),
        };
        let y = match layer.position {
            TopLeft | TopCenter | TopRight => pad,
            CenterLeft | Center | CenterRight => dy / 2,
            BottomLeft | BottomCenter | BottomRight => dy - pad,
            Custom => return (layer.x.into(), layer.y.into()),
        };
        (x.max(0), y.max(0))
    }

    pub(super) fn blit(
        &self,
        canvas: &mut [u8],
        layer: &Overlay,
        width: u32,
        height: u32,
    ) -> Result<(), ChannelError> {
        if (u64::from(width) * u64::from(height)).checked_mul(3) != Some(canvas.len() as u64)
            || !(0.0..=1.0).contains(&layer.opacity)
        {
            return Err("invalid overlay opacity or RGB24 canvas length".into());
        }
        let (left, top) = self.origin(layer, width, height);
        for (x, y, rgba) in self.pixels.enumerate_pixels() {
            let (x, y) = (left + i64::from(x), top + i64::from(y));
            if !(0..i64::from(width)).contains(&x) || !(0..i64::from(height)).contains(&y) {
                continue;
            }
            let i = usize::try_from((y * i64::from(width) + x) * 3)?;
            let [red, green, blue, a] = rgba.0;
            let alpha = f64::from(a) * layer.opacity / 255.0;
            let dst = canvas.get_mut(i..i + 3).ok_or("short RGB24 canvas")?;
            for (d, s) in dst.iter_mut().zip([red, green, blue]) {
                *d = blend(*d, s, alpha);
            }
        }
        Ok(())
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "A weighted average of two bytes is in the byte range"
)]
fn blend(dst: u8, src: u8, alpha: f64) -> u8 {
    (f64::from(dst) + (f64::from(src) - f64::from(dst)) * alpha) as u8
}

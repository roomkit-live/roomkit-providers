use super::canvas::{Patch, dimensions, size};
use super::typeface::Typeface;
use image::{Pixel, Rgba, RgbaImage};
use roomkit::{
    ChannelError,
    video::{Overlay, OverlayContent},
};
use serde_json::Value;
use swash::{
    Charmap, FontRef, GlyphMetrics,
    scale::{Render, ScaleContext, Source, image::Image},
};

#[derive(PartialEq, Eq, Clone, Copy)]
pub(super) enum Kind {
    Plain,
    Rich,
    Watermark,
}

fn color(
    layer: &Overlay,
    key: &str,
    default: [u8; 3],
    alpha: u8,
) -> Result<Rgba<u8>, ChannelError> {
    let [r, g, b] = match layer.style.get(key) {
        None => default,
        Some(Value::Null) if key == "bg_color" => return Ok(Rgba([0; 4])),
        Some(value) => serde_json::from_value::<[u8; 3]>(value.clone())?,
    };
    Ok(Rgba([r, g, b, alpha]))
}

struct Layout<'a> {
    font: FontRef<'a>,
    map: Charmap<'a>,
    advances: GlyphMetrics<'a>,
    ppem: f32,
    height: f32,
    ink: Rgba<u8>,
    background: Rgba<u8>,
    padding: u32,
    thickness: u32,
}

impl Layout<'_> {
    fn width(&self, line: &str) -> f32 {
        line.chars()
            .map(|c| self.advances.advance_width(self.map.map(c)))
            .sum()
    }

    // Wrap on word boundaries, falling back to characters for long tokens.
    // Keep the most recent words visible if the history outgrows the frame.
    fn wrap(&self, content: &str, width: f32, rows: usize) -> String {
        let mut output = Vec::new();
        let space = self.width(" ");
        for text in content.split('\n') {
            let mut line = String::new();
            let mut used = 0.0;
            for word in text.split_whitespace() {
                if !line.is_empty() {
                    if used + space + self.width(word) > width {
                        output.push(std::mem::take(&mut line));
                        used = 0.0;
                    } else {
                        line.push(' ');
                        used += space;
                    }
                }
                for ch in word.chars() {
                    let advance = self.advances.advance_width(self.map.map(ch));
                    if used + advance > width && !line.is_empty() {
                        output.push(std::mem::take(&mut line));
                        used = 0.0;
                    }
                    line.push(ch);
                    used += advance;
                }
            }
            output.push(line);
        }
        let first = output.len().saturating_sub(rows);
        output
            .into_iter()
            .skip(first)
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "Glyph origins use the nearest whole pixel within the bounded patch"
    )]
    fn draw(&self, pixels: &mut RgbaImage, line: &str, x: u32, y: u32, end: u32) {
        let mut context = ScaleContext::new();
        let mut scaler = context.builder(self.font).size(self.ppem).build();
        let renderer = Render::new(&[Source::Outline]);
        let baseline = i64::from(y) + self.font.metrics(&[]).scale(self.ppem).ascent.round() as i64;
        let mut shift = 0.0_f32;
        for ch in line.chars() {
            let glyph = self.map.map(ch);
            let left = i64::from(x) + shift.round() as i64;
            if left >= i64::from(end) {
                break;
            }
            if let Some(mask) = renderer.render(&mut scaler, glyph) {
                self.paint(pixels, &mask, left, baseline, end);
            }
            shift += self.advances.advance_width(glyph);
        }
    }

    fn paint(&self, pixels: &mut RgbaImage, mask: &Image, x: i64, y: i64, end: u32) {
        let p = mask.placement;
        if p.width == 0 {
            return;
        }
        for (dy, row) in (0..).zip(mask.data.chunks_exact(p.width as usize)) {
            let Ok(top) = u32::try_from(y - i64::from(p.top) + dy) else {
                continue;
            };
            for (dx, &coverage) in (0..).zip(row) {
                if coverage == 0 {
                    continue;
                }
                let Ok(col) = u32::try_from(x + i64::from(p.left) + dx) else {
                    continue;
                };
                let mut ink = self.ink;
                ink.0[3] = coverage;
                for offset in 0..self.thickness {
                    let col = col.saturating_add(offset);
                    if col < end
                        && let Some(dst) = pixels.get_pixel_mut_checked(col, top)
                    {
                        dst.blend(&ink);
                    }
                }
            }
        }
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "The selected font height is in 1..=512 pixels"
    )]
    fn step(&self, layer: &Overlay) -> Result<u32, ChannelError> {
        Ok(self.height.ceil() as u32 + size(layer, "line_spacing", 4)?)
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Nonnegative font metrics saturate before the image size check"
    )]
    fn lines(&self, layer: &Overlay, text: &str, rich: bool) -> Result<RgbaImage, ChannelError> {
        let lines: Vec<_> = text.split('\n').collect();
        let step = self.step(layer)?;
        let width = if rich {
            size(layer, "width", 400)?
        } else {
            let measured = lines
                .iter()
                .map(|line| self.width(line))
                .fold(0.0_f32, f32::max);
            (measured.ceil() as u32).saturating_add(self.padding * 2 + self.thickness)
        };
        let height = u32::try_from(lines.len())?
            .saturating_mul(step)
            .saturating_add(2 * self.padding);
        dimensions(width, height)?;
        let mut pixels = RgbaImage::from_pixel(width, height, self.background);
        for (row, line) in (0..).zip(lines) {
            self.draw(
                &mut pixels,
                line,
                self.padding,
                self.padding + row * step,
                width,
            );
        }
        Ok(pixels)
    }

    fn table(
        &self,
        layer: &Overlay,
        headers: &[Value],
        rows: &[Value],
    ) -> Result<RgbaImage, ChannelError> {
        let pad = self.padding;
        let row_h = size(layer, "font_size", 16)? + pad;
        let height = u32::try_from(rows.len() + 1)?
            .saturating_mul(row_h)
            .saturating_add(pad);
        let count = u32::try_from(headers.len())?;
        let cell = size(layer, "width", 400)? / count.max(1);
        let width = cell * count;
        dimensions(width, height)?;
        let header = color(layer, "table_header_bg", [50, 50, 80], 220)?;
        let border = color(layer, "table_border_color", [100; 3], 180)?;
        let mut pixels = RgbaImage::from_fn(width, height, |_, y| {
            if y < row_h {
                header
            } else if y % row_h == 0 {
                border
            } else {
                self.background
            }
        });
        for (row, values) in (0..).zip(
            std::iter::once(headers).chain(
                rows.iter()
                    .map(|v| v.as_array().map_or(&[][..], Vec::as_slice)),
            ),
        ) {
            for (col, v) in (0..count).zip(values) {
                let label = v.as_str().map_or_else(|| v.to_string(), str::to_owned);
                self.draw(
                    &mut pixels,
                    &label,
                    col * cell + pad / 2,
                    row * row_h + pad / 2,
                    (col + 1) * cell,
                );
            }
        }
        Ok(pixels)
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "swash requires bounded f32 pixel sizes"
)]
pub(super) fn render(
    font: &Typeface,
    layer: &Overlay,
    kind: Kind,
    frame: (u32, u32),
) -> Result<Option<Patch>, ChannelError> {
    let OverlayContent::Text(content) = &layer.content else {
        return Ok(None);
    };
    if content.trim().is_empty() {
        return Ok(None);
    }
    if content.len() > 65536 {
        return Err("oversized text overlay".into());
    }
    let rich = kind == Kind::Rich;
    let height = if rich {
        size(layer, "font_size", 16)? as f32
    } else {
        let scale = layer
            .style
            .get("font_scale")
            .map_or(Some(0.7), Value::as_f64)
            .ok_or("invalid font scale")?;
        (scale * 32.0) as f32
    };
    if !(1.0..=512.0).contains(&height) {
        return Err("invalid overlay font size".into());
    }
    let font = font.face()?;
    let metrics = font.metrics(&[]);
    let ppem =
        height * f32::from(metrics.units_per_em) / (metrics.ascent + metrics.descent).max(1.0);
    if !(0.0..=1024.0).contains(&ppem) || ppem == 0.0 {
        return Err("invalid overlay font metrics".into());
    }
    let background_alpha = if kind == Kind::Watermark { 255 } else { 200 };
    let layout = Layout {
        font,
        map: font.charmap(),
        advances: font.glyph_metrics(&[]).scale(ppem),
        ppem,
        height,
        ink: color(layer, "color", [255; 3], 255)?,
        background: color(layer, "bg_color", [0; 3], background_alpha)?,
        padding: size(layer, "padding", if rich { 12 } else { 8 })?,
        thickness: size(layer, "thickness", 1)?.clamp(1, 16),
    };
    let pixels = if rich
        && let Ok(Value::Object(data)) = serde_json::from_str(content)
        && let (Some(Value::Array(headers)), Some(Value::Array(rows))) =
            (data.get("headers"), data.get("rows"))
    {
        layout.table(layer, headers, rows)?
    } else if !rich && layer.id == roomkit::video::SUBTITLE_OVERLAY_ID {
        let step = layout.step(layer)?;
        let available = frame
            .0
            .saturating_sub(layout.padding * 4 + layout.thickness);
        let rows = frame.1.saturating_sub(layout.padding * 4) / step;
        let wrapped = layout.wrap(content, available as f32, rows.max(1) as usize);
        layout.lines(layer, &wrapped, false)?
    } else {
        layout.lines(layer, content, rich)?
    };
    Ok(Some(Patch {
        pixels,
        // Watermark text starts ten pixels from the edge, with four inside the box.
        padding: if kind == Kind::Watermark {
            6
        } else {
            layout.padding
        },
    }))
}

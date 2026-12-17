//! Optional RGB overlay. No system fonts or display server required.
use super::{ChannelError, Hit, VideoFrame};
use image::{Rgb, RgbImage};

const GREEN: Rgb<u8> = Rgb([47, 246, 165]);
const INK: Rgb<u8> = Rgb([7, 24, 31]);

pub(super) fn draw(frame: &VideoFrame, hits: &[Hit]) -> Result<VideoFrame, ChannelError> {
    let mut image = RgbImage::from_raw(frame.width, frame.height, frame.data.to_vec())
        .ok_or("incomplete RGB image")?;
    for hit in hits {
        let [x, y, right, bottom] = hit.pixels;
        // The decoder returns clipped, nonempty, half-open rectangles.
        for col in x..right {
            image.put_pixel(col, y, GREEN);
            image.put_pixel(col, bottom - 1, GREEN);
        }
        for row in y..bottom {
            image.put_pixel(x, row, GREEN);
            image.put_pixel(right - 1, row, GREEN);
        }
        let text = format!("{} {:.0}%", hit.label, hit.confidence * 100.0);
        caption(&mut image, x, y, &text);
    }
    Ok(VideoFrame {
        data: image.into_raw().into(),
        ..frame.clone()
    })
}

fn caption(image: &mut RgbImage, x: u32, y: u32, text: &str) {
    let scale = if image.width() >= 480 { 2 } else { 1 };
    let top = y.saturating_sub(9 * scale);
    let mut left = x;
    for letter in text.chars() {
        if left + 6 * scale > image.width() {
            break;
        }
        let columns = glyph(letter);
        for (dx, bits) in (0..).zip(columns.into_iter().chain([0])) {
            for dy in 0..9 {
                let color = if (u32::from(bits) << 1) & (1 << dy) == 0 {
                    GREEN
                } else {
                    INK
                };
                for i in 0..scale {
                    for j in 0..scale {
                        if let Some(pixel) =
                            image.get_pixel_mut_checked(left + dx * scale + i, top + dy * scale + j)
                        {
                            *pixel = color;
                        }
                    }
                }
            }
        }
        left += scale * 6;
    }
}

// Each byte describes one column, with the low bit at the top.
fn glyph(c: char) -> [u8; 5] {
    match c.to_ascii_uppercase() {
        'A' => [126, 9, 9, 9, 126],
        'B' => [127, 73, 73, 73, 54],
        'C' => [62, 65, 65, 65, 34],
        'D' => [127, 65, 65, 34, 28],
        'E' => [127, 73, 73, 73, 65],
        'F' => [127, 9, 9, 9, 1],
        'G' => [62, 65, 73, 73, 58],
        'H' => [127, 8, 8, 8, 127],
        'I' => [65, 65, 127, 65, 65],
        'J' => [32, 64, 65, 63, 1],
        'K' => [127, 8, 20, 34, 65],
        'L' => [127, 64, 64, 64, 64],
        'M' => [127, 2, 12, 2, 127],
        'N' => [127, 2, 12, 16, 127],
        'O' => [62, 65, 65, 65, 62],
        'P' => [127, 9, 9, 9, 6],
        'Q' => [62, 65, 81, 33, 94],
        'R' => [127, 9, 25, 41, 70],
        'S' => [38, 73, 73, 73, 50],
        'T' => [1, 1, 127, 1, 1],
        'U' => [63, 64, 64, 64, 63],
        'V' => [31, 32, 64, 32, 31],
        'W' => [127, 32, 24, 32, 127],
        'X' => [99, 20, 8, 20, 99],
        'Y' => [3, 4, 120, 4, 3],
        'Z' => [97, 81, 73, 69, 67],
        '0' => [62, 81, 73, 69, 62],
        '1' => [0, 66, 127, 64, 0],
        '2' => [98, 81, 73, 73, 70],
        '3' => [34, 65, 73, 73, 54],
        '4' => [24, 20, 18, 127, 16],
        '5' => [39, 69, 69, 69, 57],
        '6' => [62, 73, 73, 73, 50],
        '7' => [1, 97, 17, 9, 7],
        '8' => [54, 73, 73, 73, 54],
        '9' => [38, 73, 73, 73, 62],
        '%' => [67, 35, 8, 98, 97],
        '-' => [8; 5],
        _ => [0; 5],
    }
}

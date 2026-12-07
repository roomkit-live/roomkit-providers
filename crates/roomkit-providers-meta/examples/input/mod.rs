//! Read a PNG as a RoomKit image part for an edit or a vision question.
use roomkit_ai::{AiImagePart, image::to_data_uri};
use std::{error::Error, fs};

pub(super) fn png(path: &str) -> Result<AiImagePart, Box<dyn Error>> {
    let bytes = fs::read(path)?;
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("expected a PNG image".into());
    }
    Ok(AiImagePart::new(to_data_uri(&bytes, "image/png")))
}

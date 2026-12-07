//! Generate a PNG, or edit a reference PNG. The same RoomKit method handles both.
mod input;
use roomkit_ai::image::{GenerateOptions, ImageProvider};
use roomkit_providers_meta::{MetaImage, MetaImageConfig};
use std::{env, error::Error, io::Write};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = env::args().skip(1).collect();
    let (prompt, references) = match args.as_slice() {
        [prompt] => (prompt, Vec::new()),
        [prompt, reference] => (prompt, vec![input::png(reference)?]),
        _ => return Err("usage: muse_image PROMPT [REFERENCE.png] > OUTPUT.png".into()),
    };
    let mut config = MetaImageConfig::new(env::var("META_API_KEY")?);
    config.output_format = Some("png".into());
    let provider = MetaImage::new(config)?;
    let options = GenerateOptions {
        reference_images: references,
        ..Default::default()
    };
    let images = provider.generate(prompt, options).await?;
    let image = images.first().ok_or("Meta returned no image")?;
    std::io::stdout().lock().write_all(&image.decoded()?)?;
    Ok(())
}

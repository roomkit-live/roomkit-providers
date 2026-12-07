//! Stream a text answer, optionally about an image, using the same provider as the headset.
mod input;
use futures_util::StreamExt;
use roomkit_ai::{AiContentPart, AiContext, AiMessage, AiProvider, AiRole, AiTextPart};
use roomkit_providers_meta::{Meta, MetaConfig};
use std::{env, error::Error, io::Write};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = env::args().skip(1).collect();
    let message = match args.as_slice() {
        [prompt] => AiMessage::new(AiRole::User, prompt.as_str()),
        [prompt, image] => AiMessage::new(
            AiRole::User,
            vec![
                AiContentPart::Text(AiTextPart::new(prompt)),
                AiContentPart::Image(input::png(image)?),
            ],
        ),
        _ => return Err("usage: muse_chat PROMPT [IMAGE.png]".into()),
    };
    let model = env::var("LLM_MODEL").unwrap_or_else(|_| "muse-ember-1.0".into());
    let provider = Meta::new(MetaConfig::new(env::var("META_API_KEY")?, model))?;
    let context = AiContext {
        messages: vec![message],
        reasoning_effort: Some("minimal".into()),
        ..Default::default()
    };
    let mut text = provider.generate_stream(&context);
    let mut stdout = std::io::stdout().lock();
    while let Some(chunk) = text.next().await {
        stdout.write_all(chunk?.as_bytes())?;
        stdout.flush()?;
    }
    writeln!(stdout)?;
    Ok(())
}

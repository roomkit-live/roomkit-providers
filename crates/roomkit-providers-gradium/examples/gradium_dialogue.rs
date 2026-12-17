//! Radio Orbite. Set `GRADIUM_API_KEY` and run the example to save a French scene.
use base64::{Engine, engine::general_purpose::STANDARD};
use roomkit::{
    ChannelError,
    voice::{DialogueTurn, TtsProvider},
};
use roomkit_providers_gradium::{GradiumTtsConfig, GradiumTtsProvider};
use std::{env, fs::File, io::Write};

#[tokio::main]
async fn main() -> Result<(), ChannelError> {
    let mut config = GradiumTtsConfig::new(env::var("GRADIUM_API_KEY")?);
    if let Ok(region) = env::var("GRADIUM_REGION") {
        config.region = region;
    }
    config.output_format = "pcm".into();
    let tts = GradiumTtsProvider::new(config)?
        .with_turn_gap(6)?
        .with_padding_bonus(-0.75)?;
    let voices = [
        ("Chloé".into(), "rIYDMY3dLccdauWA".into()),
        ("Max".into(), "x7b22W95zSLZopBh".into()),
    ]
    .into();
    let mut intro = DialogueTurn::new("Chloé", "Ici Radio Orbite. Max, tu entends le signal ?");
    intro.style = Some("whispering".into());
    let turns = [
        intro,
        DialogueTurn::new(
            "Max",
            "Trois bips courts, trois bips longs, trois bips courts. Quelqu'un nous appelle !",
        ),
        DialogueTurn::new(
            "Chloé",
            "Ça vient de très près,[[ah oui]] juste sous la console.",
        ),
        DialogueTurn::new("Max", "Attends, c'est mon téléphone."),
        DialogueTurn::new(
            "Chloé",
            "[laughter] Premier contact établi. Tu devrais répondre.",
        ),
    ];
    let clip = tts.synthesize_dialogue(&turns, &voices).await?;
    let data = STANDARD.decode(
        clip.url
            .strip_prefix("data:audio/wav;base64,")
            .ok_or("expected WAV")?,
    )?;
    let mut file = File::create_new("radio-orbite.wav")?;
    file.write_all(&data)?;
    writeln!(
        std::io::stdout().lock(),
        "{}\nSaved radio-orbite.wav",
        clip.transcript.as_deref().unwrap_or_default()
    )?;
    Ok(())
}

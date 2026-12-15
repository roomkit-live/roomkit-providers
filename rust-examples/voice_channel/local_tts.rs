//! Select an in-process voice independently of recognition and the LLM.
use roomkit::{ChannelError, voice::TtsProvider};
use roomkit_providers_phonon::{PhononTtsConfig, PhononTtsProvider};
use std::sync::Arc;

pub(super) fn phonon_config() -> PhononTtsConfig {
    use std::env;

    let model = env::var("TTS_MODEL_DIR")
        .or_else(|_| env::var("TTS_MODEL"))
        .unwrap_or_else(|_| "phonon-40m-fr".into());
    let lang = env::var("TTS_LANGUAGE")
        .unwrap_or_else(|_| if model.contains("-en") { "en" } else { "fr" }.into());
    let mut config = PhononTtsConfig::new(model, lang);
    config.voice = env::var("TTS_VOICE").ok();
    config
}

pub(super) fn phonon() -> Result<Arc<dyn TtsProvider>, ChannelError> {
    let config = phonon_config();
    println!(
        "TTS | Phonon | {} | {} | local CPU",
        config.language,
        config.voice.as_deref().unwrap_or("model default")
    );
    Ok(Arc::new(PhononTtsProvider::new(config)?))
}

#[cfg(feature = "sherpa-onnx")]
pub(super) fn open(name: &str) -> Result<Arc<dyn TtsProvider>, ChannelError> {
    use roomkit_providers_pocket_tts::{PocketTtsConfig, PocketTtsProvider};
    use roomkit_providers_sherpa_onnx::{KokoroFrench, SherpaOnnxTtsProvider};
    use std::{env, path::PathBuf};
    let pocket = name == "pocket";
    let id = if pocket {
        "pocket-french-int8"
    } else {
        "kokoro-int8-multi-lang-v1_0"
    };
    let dir = match env::var_os("TTS_MODEL_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => roomkit_providers_local_models::default_models_dir()?
            .join(id)
            .join(id),
    };
    if !dir.is_dir() {
        return Err(format!(
            "missing {id} at {}; see the Sherpa-ONNX provider README",
            dir.display()
        )
        .into());
    }
    let voice = env::var("TTS_VOICE")
        .unwrap_or_else(|_| if pocket { "estelle" } else { "ff_siwis" }.into());
    let tts: Arc<dyn TtsProvider> = if pocket {
        Arc::new(PocketTtsProvider::new(PocketTtsConfig::from_directory(
            &dir, &voice,
        )?))
    } else {
        let mut model = KokoroFrench::from_directory(&dir);
        if voice != "ff_siwis" {
            model.speaker = voice
                .parse()
                .map_err(|_| "TTS_VOICE must be ff_siwis or a Kokoro speaker index")?;
        }
        Arc::new(SherpaOnnxTtsProvider::new(model))
    };
    println!("TTS | {} | {id} | {voice} | local CPU", tts.name());
    Ok(tts)
}
#[cfg(not(feature = "sherpa-onnx"))]
pub(super) fn open(_: &str) -> Result<Arc<dyn TtsProvider>, ChannelError> {
    Err("build voice_channel with --features sherpa-onnx to use a local voice".into())
}

pub(super) const SAMPLE_TEXT: &str =
    "Bonjour ! La réunion à Québec commence à quatorze heures. Est-ce que tu viens avec nous ?";

pub(super) async fn sample(path: &std::path::Path) -> Result<(), ChannelError> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use std::{env, io::Write, time::Instant};
    let name = env::var("TTS_PROVIDER").unwrap_or_else(|_| "sherpa-onnx".into());
    if !matches!(
        name.as_str(),
        "pocket" | "sherpa-onnx" | "phonon" | "llamacpp"
    ) {
        return Err(
            "choose TTS_PROVIDER=phonon, pocket, sherpa-onnx or llamacpp for a local sample".into(),
        );
    }
    let tts = super::speech::synthesizer(&name)?;
    let start = Instant::now();
    tts.warmup().await?;
    let loaded = start.elapsed();

    let synthesizing = Instant::now();
    let text = if name == "phonon" && phonon_config().language == "en" {
        "Hello! The meeting in Toronto starts at 2 PM. Are you joining us?"
    } else {
        SAMPLE_TEXT
    };
    let audio = tts.synthesize(text, None).await?;
    let generated = synthesizing.elapsed();
    let wav = STANDARD.decode(
        audio
            .url
            .strip_prefix("data:audio/wav;base64,")
            .ok_or("expected WAV")?,
    )?;
    std::fs::File::create_new(path)?.write_all(&wav)?;
    println!(
        "{} | load {} ms | synthesis {} ms | audio {:.2} s | {}",
        tts.name(),
        loaded.as_millis(),
        generated.as_millis(),
        audio.duration_seconds.unwrap_or_default(),
        path.display()
    );
    tts.close().await
}

#[cfg(all(test, feature = "sherpa-onnx"))]
mod tests {
    use super::*;
    use futures_util::{StreamExt, TryStreamExt, stream};
    use std::time::Duration;
    #[tokio::test]
    #[ignore = "requires the two French TTS model directories"]
    async fn first_audio_arrives_with_text_still_open_and_a_new_turn_can_follow_barge_in()
    -> Result<(), ChannelError> {
        for name in ["sherpa-onnx", "pocket"] {
            let tts = open(name)?;
            let text = stream::once(async {
                Ok("Bonjour, est-ce que tu peux me parler de Québec ? ".into())
            })
            .chain(stream::pending())
            .boxed();
            let mut audio = tts.synthesize_stream_input(text, None, None);
            let first = tokio::time::timeout(Duration::from_secs(20), audio.try_next())
                .await??
                .ok_or("no PCM")?;
            assert_eq!(first.sample_rate, 24_000);
            assert!(!first.data.is_empty() && !first.is_final);
            assert!(first.data.iter().any(|s| *s != 0));
            drop(audio);
            let mut next = tts.synthesize_stream("Oui.", None, None);
            let frames = tokio::time::timeout(
                Duration::from_secs(12),
                next.by_ref().try_collect::<Vec<_>>(),
            )
            .await??;
            assert!(frames.first().is_some_and(|f| !f.data.is_empty()));
            assert!(
                frames
                    .last()
                    .is_some_and(|f| f.is_final && f.data.is_empty())
            );
            assert!(
                tts.synthesize("Bonjour.", Some("missing-voice"))
                    .await
                    .is_err()
            );
            let empty = tts
                .synthesize_stream("  ", Some(""), None)
                .try_collect::<Vec<_>>()
                .await?;
            assert_eq!(empty.len(), 1);
            assert!(empty.first().unwrap().is_final);
            let invalid = tts
                .synthesize_stream("Oui. Encore.", Some("missing"), None)
                .collect::<Vec<_>>()
                .await;
            assert_eq!(invalid.len(), 1);
            assert!(invalid.first().unwrap().is_err());
            let broken =
                stream::iter([Ok("un bout".to_owned()), Err("text stream failed".into())]).boxed();
            let items = tts
                .synthesize_stream_input(broken, None, None)
                .collect::<Vec<_>>()
                .await;
            assert_eq!(items.len(), 1);
            assert!(items.first().unwrap().is_err());
            tts.close().await?;
        }
        Ok(())
    }
}

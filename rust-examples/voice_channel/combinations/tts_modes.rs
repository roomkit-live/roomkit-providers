//! Exercise the public channel with the actual provider types, without loading weights.
use super::*;
use roomkit::{Channel, voice::TtsMode};
use roomkit_providers_llamacpp::LlamaCppTtsProvider;
use roomkit_providers_phonon::{PhononTtsConfig, PhononTtsProvider};

fn check(
    tts: impl TtsProvider + 'static,
    native: bool,
    sentences: bool,
) -> Result<(), ChannelError> {
    let tts: Arc<dyn TtsProvider> = Arc::new(tts);
    assert_eq!(tts.supports_streaming_input(), native);
    assert_eq!(tts.supports_sentence_synthesis(), sentences);
    for (mode, expected) in [
        (TtsMode::Auto, Some(native || sentences)),
        (TtsMode::Batch, Some(false)),
        (TtsMode::Native, native.then_some(true)),
        (TtsMode::Adapted, (!native).then_some(true)),
        (TtsMode::Auto, Some(native || sentences)),
    ] {
        let voice: Result<VoiceChannel, _> = VoiceChannel::new(
            ChannelId::new("voice")?,
            VoiceChannelOptions {
                backend: Some(Arc::new(MockRealtimeTransport::new())),
                tts: Some(Arc::clone(&tts)),
                tts_mode: mode,
                ..Default::default()
            },
        );
        match expected {
            Some(streams) => assert_eq!(
                voice?.supports_streaming_delivery(),
                streams,
                "{} {mode:?}",
                tts.name()
            ),
            None => assert!(voice.is_err(), "{} accepted {mode:?}", tts.name()),
        }
    }
    Ok(())
}

#[test]
fn local_engines_authorize_sentences() -> Result<(), ChannelError> {
    let phonon = PhononTtsProvider::new(PhononTtsConfig::new("./unused", "fr"))?;
    check(phonon, false, true)?;
    let llama = LlamaCppTtsProvider::new("http://127.0.0.1:8081/v1", "speech")?;
    check(llama, false, true)
}

#[test]
fn hosted_engines_keep_their_text_stream_or_wait_for_the_whole_reply() -> Result<(), ChannelError> {
    let gradium = GradiumTtsProvider::new(GradiumTtsConfig::new("fixture"))?;
    check(gradium, true, false)?;
    for (model, enabled, native) in [
        ("eleven_v4_turbo", true, true),
        ("eleven_v4_turbo", false, false),
        ("eleven_v3", true, false),
    ] {
        let mut config = ElevenLabsConfig::new("fixture");
        config.model_id = model.into();
        config.stream_input = enabled;
        check(ElevenLabsTtsProvider::new(config)?, native, false)?;
    }
    Ok(())
}

#[cfg(feature = "sherpa-onnx")]
#[test]
fn sherpa_and_pocket_authorize_sentences() -> Result<(), ChannelError> {
    use roomkit_providers_pocket_tts::{PocketTtsConfig, PocketTtsProvider};
    use roomkit_providers_sherpa_onnx::{KokoroFrench, SherpaOnnxTtsProvider};
    let dir = tempfile::tempdir()?;
    let kokoro = SherpaOnnxTtsProvider::new(KokoroFrench::from_directory(dir.path()));
    check(kokoro, false, true)?;

    // Only the manifest and a reference WAV are required before warmup.
    let mut wav = hound::WavWriter::create(
        dir.path().join("sample.wav"),
        hound::WavSpec {
            channels: 1,
            sample_rate: 24_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    wav.write_sample(1_i16)?;
    wav.finalize()?;
    let manifest = serde_json::json!({
        "language":"fr", "sample_rate":24000, "default_temperature":0.6, "eos_threshold":-4,
        "voices":{"fr":"sample.wav"},
        "files":{"lm_main":"main", "lm_flow":"flow", "encoder":"enc","decoder":"dec",
                 "text_conditioner":"text","vocab_json":"vocab","token_scores_json":"scores"}
    });
    std::fs::write(dir.path().join("pocket.json"), manifest.to_string())?;
    let pocket = PocketTtsProvider::new(PocketTtsConfig::from_directory(dir.path(), "fr")?);
    check(pocket, false, true)
}

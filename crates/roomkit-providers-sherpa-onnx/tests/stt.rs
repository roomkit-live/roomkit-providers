//! Exercise the same local recognizer through batch and streaming calls.
use futures_util::{StreamExt, TryStreamExt, stream};
use roomkit::{
    ChannelError,
    voice::{AudioChunk, SttAudio, SttProvider},
};
use roomkit_providers_sherpa_onnx::{SherpaOnnxSttConfig, SherpaOnnxSttProvider};
use std::{env, fs, path::Path};

#[test]
fn a_missing_export_names_the_required_file() {
    let error =
        SherpaOnnxSttProvider::kroko_fr(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests"))
            .unwrap_err();
    assert!(error.to_string().contains("encoder.onnx"));
}

#[tokio::test]
#[ignore = "requires SHERPA_STT_MODEL_DIR, SHERPA_STT_TEST_PCM (one utterance) and SHERPA_STT_EXPECTED"]
async fn partials_endpoints_tail_and_close() -> Result<(), ChannelError> {
    let mut config = if let Ok(path) = env::var("SHERPA_STT_TEST_CONFIG") {
        SherpaOnnxSttConfig::from_json(&fs::read_to_string(path)?)?
    } else {
        SherpaOnnxSttConfig::kroko_fr()?
    };
    config.set_language("fr")?;
    let stt = SherpaOnnxSttProvider::new(config, env::var("SHERPA_STT_MODEL_DIR")?)?;
    let utterance = fs::read(env::var("SHERPA_STT_TEST_PCM")?)?;
    let expected = env::var("SHERPA_STT_EXPECTED")?;
    let chunk = AudioChunk::new(utterance.clone().into());
    let batch = stt
        .transcribe(SttAudio::Chunk(chunk.clone()), Some("fr"))
        .await?;
    assert_eq!(batch.text.to_lowercase(), expected.to_lowercase());
    let silence = vec![0; 32_000 * 4];
    let twice = [utterance.as_slice(), &silence, &utterance].concat();
    let mut chunks: Vec<_> = twice
        .chunks(640)
        .map(|b| AudioChunk::new(b.to_vec().into()))
        .collect();
    chunks.last_mut().unwrap().is_final = true;
    let results: Vec<_> = stt
        .transcribe_stream(stream::iter(chunks.into_iter().map(Ok)).boxed(), None)
        .try_collect()
        .await?;
    let finals: Vec<_> = results.iter().filter(|r| r.is_final).collect();
    assert!(!results.first().unwrap().is_final);
    assert_eq!(finals.len(), 2);
    assert!(
        finals
            .iter()
            .all(|r| r.is_speech_end && r.text == batch.text)
    );
    let silent = stt
        .transcribe(SttAudio::Chunk(AudioChunk::new(silence.into())), None)
        .await?;
    assert_eq!(silent.text, "");
    let mut invalid = chunk.clone();
    invalid.channels = 2;
    assert!(
        stt.transcribe(SttAudio::Chunk(invalid), None)
            .await
            .is_err()
    );
    if stt.supports_language_override() {
        let auto = stt
            .transcribe(SttAudio::Chunk(chunk.clone()), Some("auto"))
            .await?;
        assert_eq!(auto.language, None);
        assert_eq!(batch.language, None);
    } else {
        assert_eq!(batch.language.as_deref(), Some("fr"));
        assert!(
            stt.transcribe(SttAudio::Chunk(chunk.clone()), Some("en"))
                .await
                .is_err()
        );
    }
    stt.close().await?;
    assert!(stt.transcribe(SttAudio::Chunk(chunk), None).await.is_err());
    Ok(())
}

#[tokio::test]
async fn offline_recognizers_refuse_streaming_without_opening_graphs() -> Result<(), ChannelError> {
    use roomkit_providers_sherpa_onnx::SherpaOnnxSttOptions;
    for config in [
        r#"{"mode":"whisper"}"#,
        r#"{"mode":"moonshine"}"#,
        r#"{"mode":"qwen3_asr"}"#,
        r#"{"model_type":"nemo_transducer"}"#,
    ] {
        let options: SherpaOnnxSttOptions = serde_json::from_str(config)?;
        let stt = SherpaOnnxSttProvider::from_options(options)?;
        assert!(!stt.supports_streaming());
        assert!(!stt.keeps_stream_across_turns());
        assert!(stt.supports_batch_previews());
        let result = stt
            .transcribe_stream(stream::empty().boxed(), None)
            .try_next()
            .await
            .unwrap_err();
        assert!(result.to_string().contains("transcribe()"));
        assert!(
            stt.warmup()
                .await
                .unwrap_err()
                .to_string()
                .contains("encoder")
        );
        stt.close().await?;
        assert!(
            stt.warmup()
                .await
                .unwrap_err()
                .to_string()
                .contains("closed")
        );
    }
    Ok(())
}

#[test]
fn online_settings_control_stream_lifetime_and_preserve_defaults() -> Result<(), ChannelError> {
    use roomkit_providers_sherpa_onnx::SherpaOnnxSttOptions;
    let options: SherpaOnnxSttOptions =
        serde_json::from_str(r#"{"stream_language":"auto","enable_endpoint_detection":false}"#)?;
    let serialized = serde_json::to_value(&options)?;
    assert_eq!(serialized.get("num_threads"), Some(&serde_json::json!(2)));
    assert_eq!(
        serialized.get("tail_padding_s"),
        Some(&serde_json::json!(0.66))
    );
    let stt = SherpaOnnxSttProvider::from_options(options)?;
    assert!(stt.supports_streaming());
    assert!(stt.supports_language_override());
    assert!(!stt.supports_speech_end());
    assert!(!stt.keeps_stream_across_turns());
    assert!(!stt.supports_batch_previews());
    assert!(
        SherpaOnnxSttProvider::from_options(SherpaOnnxSttOptions {
            tail_padding_s: f64::NAN,
            ..Default::default()
        })
        .is_err()
    );
    assert!(
        SherpaOnnxSttProvider::with_runtime(SherpaOnnxSttOptions::default(), "lib.so").is_err()
    );
    Ok(())
}

#[tokio::test]
async fn qwen_accepts_a_language_per_passage_and_checks_paths_before_inference()
-> Result<(), ChannelError> {
    use roomkit_providers_sherpa_onnx::SherpaOnnxSttOptions;
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
    let options: SherpaOnnxSttOptions = serde_json::from_value(serde_json::json!({
        "mode": "qwen3_asr", "language":"fr-CA", "encoder":file, "decoder":file
    }))?;
    let provider = SherpaOnnxSttProvider::from_options(options.clone())?;
    assert!(provider.supports_language_override());
    assert!(
        provider
            .warmup()
            .await
            .unwrap_err()
            .to_string()
            .contains("conv_frontend")
    );
    let mut options = options;
    options.conv_frontend = file.into();
    let provider = SherpaOnnxSttProvider::from_options(options.clone())?;
    assert!(
        provider
            .warmup()
            .await
            .unwrap_err()
            .to_string()
            .contains("tokenizer")
    );
    options.language = "xx".into();
    assert!(SherpaOnnxSttProvider::from_options(options).is_err());
    Ok(())
}

#[tokio::test]
#[ignore = "requires SHERPA_QWEN3_DIR, SHERPA_STT_TEST_PCM, SHERPA_STT_LANGUAGE and SHERPA_STT_EXPECTED"]
async fn qwen_decodes_a_local_passage_with_and_without_a_language() -> Result<(), ChannelError> {
    use roomkit_providers_sherpa_onnx::{SherpaOnnxSttMode, SherpaOnnxSttOptions};
    let root = env::var("SHERPA_QWEN3_DIR")?;
    let path = |file: &str| format!("{root}/{file}");
    let stt = SherpaOnnxSttProvider::from_options(SherpaOnnxSttOptions {
        mode: SherpaOnnxSttMode::Qwen3Asr,
        conv_frontend: path("conv_frontend.onnx"),
        encoder: path("encoder.int8.onnx"),
        decoder: path("decoder.int8.onnx"),
        tokenizer: path("tokenizer"),
        language: String::new(),
        ..Default::default()
    })?;
    let chunk = AudioChunk::new(fs::read(env::var("SHERPA_STT_TEST_PCM")?)?.into());
    let expected = env::var("SHERPA_STT_EXPECTED")?;
    let hint = env::var("SHERPA_STT_LANGUAGE")?;
    stt.warmup().await?;
    for language in [None, Some(hint.as_str())] {
        let result = stt
            .transcribe(SttAudio::Chunk(chunk.clone()), language)
            .await?;
        assert_eq!(result.text, expected);
        assert!(result.is_final);
    }
    stt.close().await
}

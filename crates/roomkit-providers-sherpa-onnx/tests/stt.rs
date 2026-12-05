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

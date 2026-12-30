use super::*;
use roomkit::voice::{
    AudioChunk, AudioFrame, AudioFrameOptions, StreamingSttAdapter, StreamingSttAdapterOptions,
};
use std::sync::Arc;

fn provider(options: &TinyAsrSttOptions) -> Result<TinyAsrSttProvider, TinyAsrError> {
    TinyAsrSttProvider::new("missing.tzf".into(), options)
}

#[test]
fn the_spoken_language_must_be_named() {
    for tag in ["", "auto", "multi", "MULTI"] {
        let options = TinyAsrSttOptions {
            language: tag.into(),
            ..Default::default()
        };
        assert!(provider(&options).is_err(), "{tag:?}");
    }
    assert_eq!(base("fr-CA").as_deref(), Some("fr"));
    assert_eq!(base("PT_br").as_deref(), Some("pt"));
}

#[test]
fn invalid_configuration_is_rejected_before_loading() {
    let options = TinyAsrSttOptions::default();
    assert!(TinyAsrSttProvider::new(PathBuf::new(), &options).is_err());
    for threads in [0, 65] {
        let options = TinyAsrSttOptions {
            threads,
            ..Default::default()
        };
        assert!(provider(&options).is_err());
    }
}

#[test]
fn accepts_mono_16_khz_pcm16_alone() {
    let chunk = AudioChunk::new(vec![1; 640].into());
    let frame = AudioFrame::new(chunk.data.clone(), AudioFrameOptions::default()).unwrap();
    assert_eq!(pcm(SttAudio::Frame(frame)).unwrap(), chunk.data);
    for invalid in [
        AudioChunk {
            channels: 2,
            ..chunk.clone()
        },
        AudioChunk {
            sample_rate: 8000,
            ..chunk.clone()
        },
        AudioChunk {
            format: "opus".into(),
            ..chunk.clone()
        },
        AudioChunk::new(vec![0; 641].into()),
    ] {
        assert!(pcm(SttAudio::Chunk(invalid)).is_err());
    }
    assert_eq!(pcm(SttAudio::Chunk(chunk)).unwrap().len(), 640);
}

#[tokio::test]
async fn silence_needs_no_model_and_errors_name_no_path() {
    let stt = provider(&TinyAsrSttOptions::default()).unwrap();
    let silence = SttAudio::Chunk(AudioChunk::new(vec![0; 32_000].into()));
    let result = stt.transcribe(silence.clone(), None).await.unwrap();
    assert!(result.text.is_empty() && result.is_final);
    let speech = SttAudio::Chunk(AudioChunk::new(vec![1; 32_000].into()));
    for failure in [
        stt.warmup().await.unwrap_err(),
        stt.transcribe(speech, None).await.unwrap_err(),
    ] {
        let failure = failure.to_string();
        assert!(failure.contains("TinyASR pack") && !failure.contains("missing.tzf"));
    }
    stt.close().await.unwrap();
    stt.close().await.unwrap();
    assert!(stt.transcribe(silence, None).await.is_err());
    assert!(stt.warmup().await.is_err());
}

#[test]
fn voice_channel_can_adapt_the_batch_provider() {
    let stt = provider(&TinyAsrSttOptions::default()).unwrap();
    assert!(!stt.supports_streaming());
    let adapter =
        StreamingSttAdapter::new(Arc::new(stt), StreamingSttAdapterOptions::default()).unwrap();
    assert!(adapter.supports_streaming() && adapter.supports_language_override());
}

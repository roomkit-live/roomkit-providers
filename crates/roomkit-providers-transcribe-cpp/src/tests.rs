use super::*;
use roomkit::voice::{
    AudioChunk, AudioFrame, AudioFrameOptions, StreamingSttAdapter, StreamingSttAdapterOptions,
};
use std::sync::Arc;

fn provider(
    options: &TranscribeCppSttOptions,
) -> Result<TranscribeCppSttProvider, TranscribeCppError> {
    TranscribeCppSttProvider::new("missing.gguf".into(), options)
}

#[test]
fn automatic_language_and_overrides_are_scoped_to_one_call() {
    let stt = provider(&TranscribeCppSttOptions::default()).unwrap();
    let options = stt.request(None).unwrap();
    assert_eq!(options.language, None);
    assert_eq!(options.transcript_style, TranscriptStyle::Clean);
    assert_eq!(options.timestamps, TimestampKind::None);
    let stt = provider(&TranscribeCppSttOptions {
        language: "fr-CA".into(),
        transcript_mode: "verbatim".into(),
        backend: "cpu".into(),
    })
    .unwrap();
    assert_eq!(
        stt.request(Some("PT_br")).unwrap().language.as_deref(),
        Some("pt")
    );
    for auto in ["auto", "multi"] {
        assert_eq!(stt.request(Some(auto)).unwrap().language, None);
    }
    let default = stt.request(None).unwrap();
    assert_eq!(default.language.as_deref(), Some("fr"));
    assert_eq!(default.transcript_style, TranscriptStyle::Verbatim);
}

#[test]
fn invalid_configuration_is_rejected_before_loading() {
    let options = TranscribeCppSttOptions::default();
    assert!(TranscribeCppSttProvider::new(PathBuf::new(), &options).is_err());
    for invalid in [
        TranscribeCppSttOptions {
            backend: "gpu".into(),
            ..options.clone()
        },
        TranscribeCppSttOptions {
            language: "unknown".into(),
            ..options.clone()
        },
        TranscribeCppSttOptions {
            transcript_mode: "other".into(),
            ..options
        },
    ] {
        assert!(provider(&invalid).is_err());
    }
}

#[test]
fn accepts_mono_pcm16_and_checks_the_minimum_window() {
    let chunk = AudioChunk::new(vec![0; 640].into());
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
        AudioChunk::new(vec![0; 638].into()),
        AudioChunk::new(vec![0; 641].into()),
    ] {
        assert!(matches!(
            pcm(SttAudio::Chunk(invalid)),
            Err(TranscribeCppError::Audio)
        ));
    }
    assert_eq!(pcm(SttAudio::Chunk(chunk)).unwrap().len(), 640);
    assert_eq!(
        pcm(SttAudio::Chunk(AudioChunk::new(vec![0; 960_002].into())))
            .unwrap()
            .len(),
        960_002
    );
}

#[tokio::test]
async fn lazy_loading_errors_and_close() {
    let stt = provider(&TranscribeCppSttOptions::default()).unwrap();
    let empty = SttAudio::Chunk(AudioChunk::new(Bytes::new()));
    let result = stt.transcribe(empty.clone(), None).await.unwrap();
    assert!(result.text.is_empty() && result.is_final && result.language.is_none());
    let silence = SttAudio::Chunk(AudioChunk::new(vec![0; 32_000].into()));
    assert_eq!(stt.transcribe(silence, None).await.unwrap().text, "");
    assert!(
        stt.transcribe(empty.clone(), Some("unknown"))
            .await
            .is_err()
    );
    let failure = stt.warmup().await.unwrap_err().to_string();
    assert!(failure.contains("GGUF") && !failure.contains("missing.gguf"));
    stt.close().await.unwrap();
    stt.close().await.unwrap();
    assert!(stt.transcribe(empty, None).await.is_err());
    assert!(stt.warmup().await.is_err());
}

#[test]
fn voice_channel_can_adapt_the_batch_provider() {
    let stt = provider(&TranscribeCppSttOptions::default()).unwrap();
    assert!(!stt.supports_streaming());
    assert!(stt.supports_batch_previews());
    let adapter =
        StreamingSttAdapter::new(Arc::new(stt), StreamingSttAdapterOptions::default()).unwrap();
    assert!(adapter.supports_language_override());
    assert!(adapter.supports_streaming());
    assert!(adapter.requires_stream_end());
}

#[tokio::test]
#[ignore = "requires a local Cohere GGUF and a 2–30 second 16 kHz mono PCM16 speech WAV"]
async fn local_speech() {
    let mut wav = hound::WavReader::open(std::env::var_os("STT_WAV").unwrap()).unwrap();
    assert_eq!(wav.spec().channels, 1);
    assert_eq!(wav.spec().sample_rate, 16_000);
    assert_eq!(wav.spec().bits_per_sample, 16);
    let data: Vec<_> = wav
        .samples::<i16>()
        .flat_map(|s| s.unwrap().to_le_bytes())
        .collect();
    let audio = AudioChunk::new(data.into());
    let options = TranscribeCppSttOptions {
        backend: std::env::var("STT_BACKEND").unwrap_or_else(|_| "auto".into()),
        ..Default::default()
    };
    let stt =
        TranscribeCppSttProvider::new(std::env::var_os("STT_MODEL").unwrap().into(), &options)
            .unwrap();
    stt.warmup().await.unwrap();
    let first = stt
        .transcribe(SttAudio::Chunk(audio.clone()), None)
        .await
        .unwrap();
    assert!(!first.text.trim().is_empty() && first.is_final && first.language.is_none());
    let adapter =
        StreamingSttAdapter::new(Arc::new(stt), StreamingSttAdapterOptions::default()).unwrap();
    check_preview(&adapter, audio, &first.text).await;
    adapter.close().await.unwrap();
}

async fn check_preview(adapter: &StreamingSttAdapter, mut audio: AudioChunk, expected: &str) {
    use futures_util::{StreamExt, TryStreamExt, stream};
    use std::time::Duration;
    use tokio::{sync::mpsc, time::timeout};

    let (tx, rx) = mpsc::channel(1);
    let input = stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|chunk| (Ok(chunk), rx))
    });
    let mut words = adapter.transcribe_stream(input.boxed(), Some("multi"));
    let ending = audio.data.split_off(audio.data.len() - 640);
    audio.is_final = false;
    tx.send(audio).await.unwrap();
    let preview = timeout(Duration::from_secs(30), words.try_next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(!preview.is_final && !preview.text.trim().is_empty());
    tx.send(AudioChunk::new(ending)).await.unwrap();
    drop(tx);
    let result = words.try_next().await.unwrap().unwrap();
    assert!(result.is_final);
    assert_eq!(result.text, expected);
    assert!(words.next().await.is_none());
}

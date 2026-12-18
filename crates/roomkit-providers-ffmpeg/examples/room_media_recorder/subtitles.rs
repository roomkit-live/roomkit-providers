//! Route a single room's final utterances to the outgoing camera frames.
use super::{
    Arc, ChannelError, RoomId, RoomKit, Source, VideoChannelOptions, VoiceChannelOptions, env,
};
use roomkit::{
    video::{OverlayFilter, SubtitleManagerOptions, VideoPipelineConfig},
    voice::{
        SttAudio, SttMode, SttProvider, TranscriptionResult, VoiceFuture,
        pipeline::{AudioPipelineConfig, EnergyVadProvider},
    },
};
use roomkit_providers_overlay::subtitle_overlay;
use roomkit_providers_transcribe_cpp::{TranscribeCppSttOptions, TranscribeCppSttProvider};

struct TestSpeech;
impl SttProvider for TestSpeech {
    fn transcribe<'a>(
        &'a self,
        _audio: SttAudio,
        _language: Option<&'a str>,
    ) -> VoiceFuture<'a, TranscriptionResult> {
        Box::pin(async { Ok(TranscriptionResult::new("Café")) })
    }
}

fn recognizer(source: &Source) -> Result<Arc<dyn SttProvider>, ChannelError> {
    if matches!(source, Source::Check(_)) {
        return Ok(Arc::new(TestSpeech));
    }
    let path = env::var_os("STT_MODEL").ok_or("set STT_MODEL to a local Cohere Transcribe GGUF")?;
    let mut options = TranscribeCppSttOptions::default();
    if let Ok(language) = env::var("STT_LANGUAGE") {
        options.language = language;
    }
    if let Ok(backend) = env::var("STT_BACKEND") {
        options.backend = backend;
    }
    if let Ok(mode) = env::var("STT_TRANSCRIPT_MODE") {
        options.transcript_mode = mode;
    }
    Ok(Arc::new(TranscribeCppSttProvider::new(
        path.into(),
        &options,
    )?))
}

pub(super) fn configure(
    kit: &RoomKit,
    room: &RoomId,
    source: &Source,
    voice: &mut VoiceChannelOptions,
    video: &mut VideoChannelOptions,
) -> Result<Arc<OverlayFilter>, ChannelError> {
    voice.stt = Some(recognizer(source)?);
    voice.stt_mode = SttMode::Batch;
    voice.pipeline = Some(AudioPipelineConfig {
        vad: Some(Arc::new(EnergyVadProvider::default())),
        ..Default::default()
    });
    let filter = subtitle_overlay(
        kit,
        None,
        SubtitleManagerOptions {
            room_id: Some(room.clone()),
            ..Default::default()
        },
    )?;
    video.pipeline = Some(VideoPipelineConfig {
        filters: vec![Arc::<OverlayFilter>::clone(&filter)],
        ..Default::default()
    });
    println!("Subtitles enabled. Speak in short phrases and pause between them.");
    Ok(filter)
}

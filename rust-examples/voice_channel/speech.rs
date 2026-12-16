//! Choose recognition and synthesis independently for the same voice channel.
mod llama;
mod local_text;
mod transcribe;
use super::{deepgram, profile::Profile};
use roomkit::{
    ChannelError, VoiceChannelOptions,
    voice::{
        SttProvider, TtsProvider, TtsStreamFilter, VoiceBackend, pipeline::AudioPipelineConfig,
    },
};
use roomkit_providers_elevenlabs::{ElevenLabsConfig, ElevenLabsTtsProvider};
use roomkit_providers_gradium::{
    GradiumSttConfig, GradiumSttProvider, GradiumTtsConfig, GradiumTtsProvider,
};
use std::{env, sync::Arc};

pub(super) fn options(
    backend: Arc<dyn VoiceBackend>,
    profile: Option<&Profile>,
) -> Result<VoiceChannelOptions, ChannelError> {
    let stt = recognizer()?;
    let tts = synthesizer(&env::var("TTS_PROVIDER").unwrap_or_else(|_| "elevenlabs".into()))?;
    Ok(VoiceChannelOptions {
        stt: Some(stt),
        tts: Some(Profile::speech(profile, tts)?),
        tts_filter: Some(text_filter()),
        pipeline: pipeline(backend.feeds_aec_reference())?,
        backend: Some(backend),
        ..Default::default()
    })
}

pub(super) fn text_filter() -> Arc<dyn TtsStreamFilter> {
    if env::var("LLM_PROVIDER").as_deref().unwrap_or("llamacpp") == "llamacpp" {
        Arc::new(local_text::LocalSpeechText::default())
    } else {
        Arc::new(shared::SpokenMarkdown::default())
    }
}

pub(super) fn pipeline(native_aec: bool) -> Result<Option<AudioPipelineConfig>, ChannelError> {
    let vad = super::vad::selected()?;
    let turn_detector = super::turn::selected(vad.is_some())?;
    let mut pipeline = AudioPipelineConfig {
        vad,
        turn_detector,
        ..Default::default()
    };
    super::capture::configure(&mut pipeline, native_aec, true)?;
    super::output_gain::configure(&mut pipeline)?;
    match env::var("VOICE_BACKCHANNEL").as_deref() {
        Ok("phrases") => {
            use roomkit::voice::{
                InterruptionConfig, InterruptionStrategy, PhraseBackchannelDetector,
            };
            pipeline.interruption = Some(InterruptionConfig {
                strategy: InterruptionStrategy::Semantic,
                ..Default::default()
            });
            pipeline.backchannel_detector = Some(Arc::new(PhraseBackchannelDetector::new(
                roomkit::voice::PhraseBackchannelDetectorOptions {
                    cut_without_words: false,
                    ..Default::default()
                },
            )));
            println!("RoomKit backchannel | English and French phrases | semantic interruption");
        }
        Ok("off") | Err(env::VarError::NotPresent) => {}
        _ => return Err("VOICE_BACKCHANNEL must be off or phrases".into()),
    }
    let active = !pipeline.postprocessors.is_empty()
        || pipeline.agc.is_some()
        || pipeline.agc_config.is_some()
        || pipeline.vad.is_some()
        || pipeline.denoiser.is_some()
        || pipeline.debug_taps.is_some()
        || pipeline.interruption.is_some();
    Ok(active.then_some(pipeline))
}

pub(super) fn recognizer() -> Result<Arc<dyn SttProvider>, ChannelError> {
    match env::var("STT_PROVIDER").as_deref().unwrap_or("deepgram") {
        "sherpa-onnx" => super::sherpa::open(),
        "llamacpp" => llama::recognizer(),
        "transcribe-cpp" => transcribe::recognizer(),
        "deepgram" => Ok(Arc::new(deepgram::open()?)),
        "meta" => Ok(Arc::new(super::diarization::recognizer()?)),
        "gradium" => {
            let mut config = GradiumSttConfig::new(env::var("GRADIUM_API_KEY")?);
            config.language = Some(env::var("STT_LANGUAGE").unwrap_or_else(|_| "fr".into()));
            if let Ok(region) = env::var("GRADIUM_REGION") {
                config.region = region;
            }
            if let Ok(value) = env::var("GRADIUM_VAD_THRESHOLD") {
                config.vad_threshold = value.parse()?;
            }
            if let Ok(value) = env::var("GRADIUM_VAD_STEPS") {
                config.vad_steps = value.parse()?;
            }
            println!(
                "Gradium STT | {} | inactivity threshold {} | {} consecutive steps",
                config.model_name, config.vad_threshold, config.vad_steps
            );
            Ok(Arc::new(GradiumSttProvider::new(config)?))
        }
        _ => Err(
            "STT_PROVIDER must be meta, deepgram, gradium, sherpa-onnx, transcribe-cpp or llamacpp"
                .into(),
        ),
    }
}

pub(super) fn synthesizer(name: &str) -> Result<Arc<dyn TtsProvider>, ChannelError> {
    match name {
        "phonon" => super::local_tts::phonon(),
        "sherpa-onnx" | "pocket" => super::local_tts::open(name),
        "llamacpp" => llama::synthesizer(),
        "elevenlabs" => {
            let mut config = ElevenLabsConfig::new(env::var("ELEVENLABS_API_KEY")?);
            config.stream_input = true;
            config.output_format = "pcm_16000".into();
            Ok(Arc::new(ElevenLabsTtsProvider::new(config)?))
        }
        "gradium" => {
            let mut config = GradiumTtsConfig::new(env::var("GRADIUM_API_KEY")?);
            if let Ok(region) = env::var("GRADIUM_REGION") {
                config.region = region;
            }
            if let Ok(voice) = env::var("GRADIUM_VOICE_ID") {
                config.voice_id = voice;
            }
            println!(
                "Gradium TTS | {} | {}",
                config.model_name, config.output_format
            );
            Ok(Arc::new(GradiumTtsProvider::new(config)?))
        }
        _ => Err(
            "TTS_PROVIDER must be elevenlabs, gradium, sherpa-onnx, phonon, pocket or llamacpp"
                .into(),
        ),
    }
}

pub(super) async fn check_model() -> Result<(), ChannelError> {
    use roomkit::voice::{AudioChunk, SttAudio};
    let provider = if env::var("STT_PROVIDER").as_deref() == Ok("transcribe-cpp") {
        transcribe::recognizer()?
    } else {
        super::sherpa::open()?
    };
    provider.warmup().await?;
    let silence = AudioChunk::new(vec![0; 64_000].into());
    provider.transcribe(SttAudio::Chunk(silence), None).await?;
    provider.close().await?;
    println!("Local STT model loaded and decoded audio.");
    Ok(())
}

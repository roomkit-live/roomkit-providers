//! A headset and a single voice assistant in a RoomKit room.
#![expect(
    clippy::print_stdout,
    reason = "tell the caller when the microphone is ready"
)]

mod assistant;
mod capture;
#[path = "../shared/voice_classifier.rs"]
mod classifier;
#[path = "../shared/voice_deepgram.rs"]
mod deepgram;
mod denoise;
#[path = "../shared/voice_device.rs"]
mod device;
mod diagnostics;
mod diarization;
mod enrol;
mod local_tts;
mod output_compare;
mod output_gain;
mod profile;
mod reminder;
mod sherpa;
mod speech;
mod turn;
mod vad;
mod webcam;
use webcam::Webcam;

#[cfg(test)]
mod combinations;

use roomkit::{
    AttachChannelOptions, ChannelError, CreateRoomOptions, RoomKit, RoomKitOptions, VoiceChannel,
    framework_aware,
    model::{ChannelId, ParticipantId, RoomId},
    voice::{VoiceBackend, VoiceChannelSession, VoiceSession, VoiceSessionOptions},
};
use roomkit_providers_local_audio::LocalAudioBackend;
use std::{env, sync::Arc};

#[tokio::main]
async fn main() -> Result<(), ChannelError> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if let Some((mode, profiling)) = webcam_mode(&args) {
        return run(mode, profiling).await;
    }
    match args.as_slice() {
        [] => run(Mode::Chat, false).await,
        [flag, rest @ ..] if flag == "--diarization" => diarization::command(rest).await,
        [flag, path] if flag == "--compare-output-gain" => output_compare::run(path.as_ref()).await,
        [flag, path] if flag == "--sample-local-tts" => local_tts::sample(path.as_ref()).await,
        [flag] if flag == "--enrol" => enrol::run().await,
        [flag] if flag == "--check-stt-model" => speech::check_model().await,
        [flag] if flag == "--profile" => run(Mode::Chat, true).await,
        [flag] if flag == "--reminder" => run(Mode::Reminder, false).await,
        [flag] if flag == "--help" || flag == "-h" => {
            println!(
                "voice_channel [--reminder | --profile | --webcam [--profile] | --webcam-stream [--profile] | --webcam-people [--profile] | --diarization [--profile] [INPUT.wav] | --diarization --multitalker INPUT.wav | --enrol | --check-stt-model | --sample-local-tts OUTPUT.wav | --compare-output-gain NEW.wav]\n  --webcam        Use describe_webcam with RoomKit Tools camera_capture (feature local-video, FFmpeg on Linux). The model decides when to capture.\n  --webcam-stream  Keep the camera open with Nokhwa. The assistant can request the latest local description.\n  VISION_PEOPLE_MODEL  Local YOLO26n ONNX for --webcam-people. No vision LLM needed.\n  VISION_INTERVAL_MS  Minimum interval between live analyses (default 2000).\n  WEBCAM_DEVICE   Local camera index (default 0).\n  VISION_TRACE_TEXT  Set to 1 with --profile to log live webcam descriptions.\n  VISION_MODEL / VISION_MMPROJ  Local multimodal GGUF and its projector. Defaults to Qwen3-VL-2B-Instruct via llama.cpp.\n  VOICE_DIARIZATION  meta (default), nemotron (activity and Kroko) or parakeet (per-speaker STT with local VAD).\n  NEMOTRON_DIAR_MODEL  Optional path to the Sortformer v3 ONNX file.\n  VOICE_OUTPUT_GAIN_DB  Optional playback attenuation in dB, e.g. -6.\n  VOICE_GREETING  Words spoken on connection.\n  VOICE_CUT_NOTE  Interruption guidance: brief (local default), full (hosted default), or off (omit playback metadata from the LLM).\n  VOICE_TRACE_TEXT  Set to 1 with --profile to show STT transcripts, recognized backchannels and streamed LLM text sent to TTS.\n  DEBUG_TAPS_DIR  Save microphone and playback WAVs (06 before output gain, 07 after), including pre-AEC microphone and speaker reference with native AEC, post_agc with gain enabled, and a numbered WAV for each completed local VAD segment.\n  VOICE_AGC       off (default), simple (RoomKit), or webrtc (WebRTC AGC2, feature webrtc-agc).\n  DENOISE         off (default), dpdfnet for noise, or voxlock to isolate one speaker.\n  VOXLOCK_ENROLLMENT  saved (default, reuse the WAV) or auto (learn from this microphone session).\n  VOXLOCK_VOICE_SAMPLE  Select a different WAV in saved mode.\n  VOXLOCK_MODEL_DIR  Directory containing the VoxLock INT8 export.\n  VOICE_VAD       provider (default except for llama.cpp and transcribe.cpp STT), energy, or ten (local Sherpa-ONNX TEN-VAD).\n  VOICE_BACKCHANNEL  off (default) or phrases for English and French acknowledgements during playback.\n  VOICE_TURN_DETECTOR  off (default) or smart-turn (local CPU, with local VAD).\n  SMART_TURN_THRESHOLD  Completion probability (default 0.5).\n  TEN_VAD_THRESHOLD  Speech probability for TEN-VAD (default 0.35).\n  STT_PROVIDER    deepgram (default), gradium, meta (diarization), sherpa-onnx, transcribe-cpp or llamacpp (realtime).\n  STT_MODEL       Local Cohere Transcribe 2 or Nano GGUF for transcribe-cpp.\n  STT_BACKEND / STT_TRANSCRIPT_MODE  transcribe.cpp device (auto by default) and style (clean or verbatim).\n  STT_BASE_URL / STT_MODEL  llama.cpp transcription API base including /v1 and served model alias. Defaults to local energy VAD when VOICE_VAD is unset.\n  CLASSIFIER      off (default), jev, gemini, openai, llamacpp, mlx, nemotron or system_one for speaking decisions.\n  CLASSIFIER_MODEL / CLASSIFIER_BASE_URL  Model override. For llama.cpp use a managed GGUF or an alias and /v1 URL. For system_one use a server root and alias. For nemotron set the server root to use Nemotron 3.5 Decision 8B BF16.\n  CLASSIFIER_API_KEY  Optional bearer for system_one. Hosted models use TYPESAFE_API_KEY, GEMINI_API_KEY or OPENAI_API_KEY.\n  CLASSIFIER_PYTHON  Absolute path to the MLX Python executable. Set CLASSIFIER_MODEL to the local decision checkpoint directory.\n  CLASSIFIER_SERVER_BINARY  Optional executable for the managed decision model.\n  VOICE_ASSISTANT_NAME  Name recognized by the speaking policy (default Claude).\n  SHERPA_STT_MODEL  kroko-fr (default), nemotron, or a transducer JSON file.\n  LLM_PROVIDER    llamacpp (default), anthropic, or meta (Muse Ember).\n  LLM_BASE_URL    Optional existing llama.cpp chat API base including /v1.\n  LLM_MODEL       Served alias with LLM_BASE_URL, local GGUF or Hugging Face reference for managed llama.cpp, or Anthropic or Meta model ID.\n  LLM_SERVER_BINARY  Optional llama-server executable for the local conversation model.\n  VOICE_REASONING_PROVIDER  Optional specialist: llamacpp (Qwen3-4B), anthropic (Sonnet), or meta (Muse Spark). Hosted specialists use medium effort.\n  VOICE_REASONING_MODEL  Override the specialist model. A GGUF alone selects llama.cpp.\n  TTS_PROVIDER    elevenlabs (default), gradium, sherpa-onnx (Kokoro), phonon, pocket, or llamacpp (HTTP speech).\n  TTS_BASE_URL    llama-server API base including /v1.\n  TTS_MODEL       Cached Phonon name (default phonon-40m-fr) or llama.cpp alias.\n  TTS_LANGUAGE    Phonon text normalization language (fr or en).\n  TTS_REFERENCE_WAV  Optional llama.cpp speaker WAV and adjacent .txt transcript for every phrase.\n  TTS_VOICE       Phonon speaker, ff_siwis for Kokoro or estelle/fabien for French Pocket.\n  TTS_MODEL_DIR   Path to a compatible local TTS export.\n  --sample-local-tts  Write a voice sample without opening the microphone.\n  --enrol         Read the displayed passage aloud to save a reusable VoxLock voice.\n  --check-stt-model  Load the selected Sherpa or transcribe.cpp model and decode silence without opening a microphone.\n  --profile       Time the first and subsequent spoken turns.\n  --reminder      Deliver a reminder after the first spoken reply. Press Ctrl+C to quit."
            );
            Ok(())
        }
        _ => Err("usage: voice_channel [--reminder | --profile | --webcam [--profile] | --webcam-stream [--profile] | --webcam-people [--profile] | --diarization [--profile] [INPUT.wav] | --diarization --multitalker INPUT.wav | --enrol | --check-stt-model | --sample-local-tts OUTPUT.wav | --compare-output-gain NEW.wav]".into()),
    }
}

fn webcam_mode(args: &[std::ffi::OsString]) -> Option<(Mode, bool)> {
    let (flag, profiling) = match args {
        [flag] => (flag, false),
        [flag, profile] if profile == "--profile" => (flag, true),
        [profile, flag] if profile == "--profile" => (flag, true),
        _ => return None,
    };
    match flag.to_str()? {
        "--webcam" => Some((Mode::Webcam, profiling)),
        "--webcam-stream" => Some((Mode::WebcamStream, profiling)),
        "--webcam-people" => Some((Mode::WebcamPeople, profiling)),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Chat,
    Reminder,
    Webcam,
    WebcamStream,
    WebcamPeople,
}

async fn run(mode: Mode, profiling: bool) -> Result<(), ChannelError> {
    let kit = RoomKit::new(RoomKitOptions {
        telemetry: profiling.then(|| {
            let metrics: Arc<dyn roomkit::telemetry::TelemetryProvider> =
                Arc::new(profile::metrics::ModelLatency);
            metrics.into()
        }),
        ..Default::default()
    });
    let result = run_session(&kit, mode, profiling).await;
    result.and(kit.close().await.map_err(Into::into))
}

async fn run_session(kit: &RoomKit, mode: Mode, profiling: bool) -> Result<(), ChannelError> {
    let reminder_enabled = mode == Mode::Reminder;
    let mic = ChannelId::new("voice")?;
    let assistant = ChannelId::new("assistant")?;
    let room = kit.create_room(CreateRoomOptions::default()).await?.id;
    let camera = Webcam::open(kit, mode, profiling).await?;
    let backend = Arc::new(device::open(false)?);
    if reminder_enabled {
        diagnostics::observe(kit, &backend)?;
    }
    let profile = profiling
        .then(|| profile::Profile::install(kit, &backend, &assistant))
        .transpose()?;
    let voice = VoiceChannel::new(
        mic.clone(),
        speech::options(Arc::<LocalAudioBackend>::clone(&backend), profile.as_ref())?,
    )?;
    kit.register_channel(framework_aware(voice.clone()))?;
    assistant::register(kit, assistant.clone(), camera.as_ref()).await?;
    kit.attach_channel(&room, &assistant, AttachChannelOptions::default())
        .await?;
    let binding = kit
        .attach_channel(&room, &mic, AttachChannelOptions::default())
        .await?;
    let session = headset_session(kit, &room, mic).await?;
    let input = voice.bind_session(Arc::clone(&session), &room, binding)?;
    let reminder = reminder_enabled.then(|| {
        Box::pin(reminder::on_first_reply(
            kit, &backend, &session, &assistant,
        ))
    });
    let conversation = listen(&voice, &backend, &session, &input, reminder).await;
    voice.unbind_session(&session);
    let stopped = input.wait().await;
    if let Some(camera) = camera {
        camera.close(kit).await?;
    }
    conversation.and(stopped)
}

async fn headset_session(
    kit: &RoomKit,
    room: &RoomId,
    mic: ChannelId,
) -> Result<Arc<VoiceSession>, ChannelError> {
    let caller = ParticipantId::new("caller")?;
    kit.ensure_participant(
        room,
        &mic,
        &caller,
        roomkit::EnsureParticipantOptions {
            display_name: Some("Caller".into()),
            ..Default::default()
        },
    )
    .await?;
    Ok(Arc::new(VoiceSession::new(
        "headset".into(),
        room.clone(),
        caller,
        mic,
        VoiceSessionOptions::default(),
    )))
}

async fn listen(
    voice: &VoiceChannel,
    backend: &LocalAudioBackend,
    session: &Arc<VoiceSession>,
    input: &VoiceChannelSession,
    reminder: Option<impl Future<Output = Result<(), ChannelError>>>,
) -> Result<(), ChannelError> {
    backend
        .accept_shared(Arc::clone(session), Arc::new(()))
        .await?;
    let aec = if backend.feeds_aec_reference() {
        "WebRTC"
    } else {
        "off"
    };
    let greeting =
        env::var("VOICE_GREETING").unwrap_or_else(|_| match env::var("TTS_PROVIDER").as_deref() {
            Ok("phonon") if local_tts::phonon_config().language == "fr" => {
                "Bonjour, je t’écoute.".into()
            }
            Ok("pocket" | "sherpa-onnx" | "llamacpp") => "Bonjour, je t’écoute.".into(),
            _ => "Hello, I'm listening.".into(),
        });
    let listening = async {
        tokio::select! {
            ended = input.wait() => {
                ended?;
                Err("local voice input disconnected".into())
            }
            stopped = tokio::signal::ctrl_c() => Ok(stopped?),
        }
    };
    let greet_and_remind = async {
        voice.say(session, &greeting, None).await?;
        println!("Listening (AEC: {aec}). Press Ctrl+C to quit.");
        if let Some(deliver) = reminder {
            deliver.await?;
        }
        Ok(())
    };
    reminder::while_listening(listening, greet_and_remind).await
}

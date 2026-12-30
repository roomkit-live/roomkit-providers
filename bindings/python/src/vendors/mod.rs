//! The vendors the module holds, one module each. A vendor's part is its
//! configuration, how its provider is built from it and the names `RoomKit`
//! knows the provider by: what `vendor::Vendor` asks. Every entry Python
//! calls, and everything a built provider does, is written once for all of
//! them, in `vendor` and in `provider`.
//!
//! Adding a provider adds its module here, and its line in [`VENDORS`]; an
//! image provider, its line in [`IMAGE_VENDORS`]; an email provider, its
//! line in [`EMAIL_VENDORS`]; an SMS provider, its line in [`SMS_VENDORS`];
//! an RCS provider, its line in [`RCS_VENDORS`]; a Messenger provider, its
//! line in [`MESSENGER_VENDORS`]; a Telegram provider, its line in
//! [`TELEGRAM_VENDORS`]; a Teams provider, its line in [`TEAMS_VENDORS`];
//! an HTTP webhook provider, its line in [`HTTP_VENDORS`]; a Discord
//! provider, its line in [`DISCORD_VENDORS`]; a Buzz provider, its line in
//! [`BUZZ_VENDORS`].

use super::buzz_vendor::BuzzEntries;
use super::classifier::Entry;
use super::discord_vendor::DiscordEntries;
use super::email_vendor::EmailEntries;
use super::http_vendor::HttpEntries;
use super::image_vendor::ImageEntries;
use super::messenger_vendor::MessengerEntries;
use super::rcs_vendor::RcsEntries;
use super::realtime::RealtimeEntry;
use super::sms_vendor::SmsEntries;
use super::teams_vendor::TeamsEntries;
use super::telegram_vendor::TelegramEntries;
use super::vendor::Entries;
use super::vision::VisionEntry;

mod anthropic;
mod apple_vision;
mod azure;
mod azure_image;
mod azure_mai_stt;
mod azure_speech_tts;
mod bedrock;
mod bedrock_realtime;
mod bot_discord;
mod botapi_telegram;
mod botframework_teams;
mod cerebras;
mod deepgram_realtime;
mod deepgram_stt;
mod deepseek;
mod elasticemail_email;
mod elevenlabs_realtime;
mod elevenlabs_tts;
mod facebook_messenger;
mod fish_audio_realtime;
mod fish_audio_tts;
mod fluxions_tts;
mod gemini;
mod gemini_classifiers;
mod gemini_image;
mod gemini_realtime;
mod gemini_recording_stt;
mod gemini_transcribe_stt;
mod gemini_tts;
mod gemini_vision;
mod gradium_stt;
mod gradium_tts;
mod grok_tts;
mod inworld_stt;
mod jev_classifiers;
mod kimi;
mod litellm;
mod llamacpp;
mod llamacpp_classifiers;
mod meta;
mod meta_image;
mod meta_media;
mod meta_realtime;
mod meta_stt;
mod minimax;
mod mistral;
mod mlx_audio_stt;
mod mlx_classifiers;
mod muse_inference;
mod neutts_tts;
mod ollama;
mod openai;
mod openai_classifiers;
mod openai_image;
mod openai_live_realtime;
mod openai_realtime;
mod openai_vision;
mod openrouter;
mod openrouter_image;
mod parakeet_stt;
mod personaplex_realtime;
mod phonon_tts;
mod pocket_tts;
mod polargrid;
mod qwen;
mod qwen_audio_stt;
mod qwen_audio_tts;
mod qwen_realtime;
mod relay_buzz;
mod rime_realtime;
mod rime_stt;
mod rime_tts;
mod sendgrid_email;
mod sherpa_onnx_stt;
mod sherpa_onnx_tts;
mod sinch_sms;
mod soniox_realtime;
mod system_one_classifiers;
mod telnyx_rcs;
mod telnyx_sms;
mod tinyasr_stt;
mod transcribe_cpp_stt;
mod xai_realtime;

mod twilio_rcs;
mod twilio_sms;
mod uzu;
mod vercel;
mod vertex;
mod vllm;
mod voicemeup_sms;
mod vosk_stt;
mod voxtral_stt;
mod voxtral_tts;
mod webhook_http;
mod xai;
mod xai_image;
mod zonos_tts;

/// The engines this build embeds on demand, by the feature that adds each.
pub(crate) static ENGINES: &[&str] = &[
    #[cfg(all(target_os = "linux", feature = "uzu-vulkan"))]
    "uzu-vulkan",
];

/// The entries of every vendor.
pub(crate) static VENDORS: &[Entries] = &[
    Entries::of::<anthropic::Anthropic>(),
    Entries::of::<gemini::Gemini>(),
    Entries::of::<vertex::GeminiVertex>(),
    Entries::of::<mistral::Mistral>(),
    Entries::of::<ollama::Ollama>(),
    Entries::of::<polargrid::PolarGrid>(),
    Entries::of::<openai::OpenAi>(),
    Entries::of::<llamacpp::LlamaCpp>(),
    Entries::of::<uzu::Uzu>(),
    Entries::of::<deepseek::DeepSeek>(),
    Entries::of::<kimi::Kimi>(),
    Entries::of::<minimax::MiniMax>(),
    Entries::of::<xai::Xai>(),
    Entries::of::<cerebras::Cerebras>(),
    Entries::of::<qwen::Qwen>(),
    Entries::of::<meta::Meta>(),
    Entries::of::<muse_inference::MuseInference>(),
    Entries::of::<openrouter::OpenRouter>(),
    Entries::of::<vercel::Vercel>(),
    Entries::of::<bedrock::Bedrock>(),
    Entries::of::<litellm::LiteLlm>(),
    Entries::of::<azure::AzureAi>(),
    Entries::of::<vllm::Vllm>(),
];

/// The entries of every image vendor (RFC §25).
pub(crate) static IMAGE_VENDORS: &[ImageEntries] = &[
    ImageEntries::of::<azure_image::AzureImage>(),
    ImageEntries::of::<openai_image::OpenAiImage>(),
    ImageEntries::of::<gemini_image::GeminiImage>(),
    ImageEntries::of::<openrouter_image::OpenRouterImage>(),
    ImageEntries::of::<xai_image::XaiImage>(),
    ImageEntries::of::<meta_image::MetaImage>(),
];

/// The entries of every email vendor (RFC Appendix A.2).
pub(crate) static EMAIL_VENDORS: &[EmailEntries] = &[
    EmailEntries::of::<sendgrid_email::SendGrid>(),
    EmailEntries::of::<elasticemail_email::ElasticEmail>(),
];

/// The entries of every SMS vendor (RFC Appendix A.1).
pub(crate) static SMS_VENDORS: &[SmsEntries] = &[
    SmsEntries::of::<twilio_sms::TwilioSms>(),
    SmsEntries::of::<sinch_sms::SinchSms>(),
    SmsEntries::of::<telnyx_sms::TelnyxSms>(),
    SmsEntries::of::<voicemeup_sms::VoiceMeUpSms>(),
];

/// The entries of every RCS vendor (RFC Appendix A.7).
pub(crate) static RCS_VENDORS: &[RcsEntries] = &[
    RcsEntries::of::<twilio_rcs::TwilioRcs>(),
    RcsEntries::of::<telnyx_rcs::TelnyxRcs>(),
];

/// The entries of every Messenger vendor (RFC Appendix A.5).
pub(crate) static MESSENGER_VENDORS: &[MessengerEntries] =
    &[MessengerEntries::of::<facebook_messenger::FacebookMessenger>()];

/// The entries of every Telegram vendor (RFC Appendix A.13).
pub(crate) static TELEGRAM_VENDORS: &[TelegramEntries] =
    &[TelegramEntries::of::<botapi_telegram::TelegramBot>()];

/// The entries of every Teams vendor (RFC Appendix A.6).
pub(crate) static TEAMS_VENDORS: &[TeamsEntries] =
    &[TeamsEntries::of::<botframework_teams::BotFrameworkTeams>()];

/// The entries of every HTTP webhook vendor.
pub(crate) static HTTP_VENDORS: &[HttpEntries] = &[HttpEntries::of::<webhook_http::WebhookHttp>()];

/// The entries of every Discord vendor.
pub(crate) static DISCORD_VENDORS: &[DiscordEntries] =
    &[DiscordEntries::of::<bot_discord::DiscordBot>()];

/// The entries of every Buzz vendor.
pub(crate) static BUZZ_VENDORS: &[BuzzEntries] =
    &[BuzzEntries::of::<relay_buzz::BuzzRelayVendor>()];

/// Speech recognizers registered by the Python binding.
pub(crate) static MEDIA_VENDORS: &[super::media::Entry] =
    &[super::media::Entry::of::<meta_media::Meta>()];

pub(crate) static STT_VENDORS: &[super::stt::SttEntry] = &[
    super::stt::SttEntry::of::<azure_mai_stt::AzureMai>(),
    super::stt::SttEntry::of::<gemini_transcribe_stt::Live>(),
    super::stt::SttEntry::of::<gemini_recording_stt::Batch>(),
    super::stt::SttEntry::of::<meta_stt::Meta>(),
    super::stt::SttEntry::of::<deepgram_stt::Deepgram>(),
    super::stt::SttEntry::of::<gradium_stt::Gradium>(),
    super::stt::SttEntry::of::<rime_stt::Rime>(),
    super::stt::SttEntry::of::<qwen_audio_stt::QwenAudio>(),
    super::stt::SttEntry::of::<voxtral_stt::Voxtral>(),
    super::stt::SttEntry::of::<sherpa_onnx_stt::SherpaOnnx>(),
    super::stt::SttEntry::of::<inworld_stt::Inworld>(),
    super::stt::SttEntry::of::<mlx_audio_stt::MlxAudio>(),
    super::stt::SttEntry::of::<parakeet_stt::Parakeet>(),
    super::stt::SttEntry::of::<tinyasr_stt::TinyAsr>(),
    super::stt::SttEntry::of::<transcribe_cpp_stt::TranscribeCpp>(),
    super::stt::SttEntry::of::<vosk_stt::Vosk>(),
];

/// Speech synthesizers registered by the Python binding.
pub(crate) static TTS_VENDORS: &[super::tts::TtsEntry] = &[
    super::tts::TtsEntry::of::<neutts_tts::NeuTts>(),
    super::tts::TtsEntry::of::<azure_speech_tts::AzureSpeech>(),
    super::tts::TtsEntry::of::<fluxions_tts::Fluxions>(),
    super::tts::TtsEntry::of::<voxtral_tts::Voxtral>(),
    super::tts::TtsEntry::of::<rime_tts::Rime>(),
    super::tts::TtsEntry::of::<qwen_audio_tts::QwenAudio>(),
    super::tts::TtsEntry::of::<grok_tts::Grok>(),
    super::tts::TtsEntry::of::<pocket_tts::Pocket>(),
    super::tts::TtsEntry::of::<sherpa_onnx_tts::Sherpa>(),
    super::tts::TtsEntry::of::<elevenlabs_tts::ElevenLabs>(),
    super::tts::TtsEntry::of::<gradium_tts::Gradium>(),
    super::tts::TtsEntry::of::<fish_audio_tts::FishAudio>(),
    super::tts::TtsEntry::of::<gemini_tts::Gemini>(),
    super::tts::TtsEntry::of::<phonon_tts::Phonon>(),
    super::tts::TtsEntry::of::<zonos_tts::Zonos>(),
];

pub(crate) static CLASSIFIERS: &[Entry] = &[
    Entry::of::<gemini_classifiers::Gemini>(),
    Entry::of::<openai_classifiers::OpenAi>(),
    Entry::of::<jev_classifiers::Jev>(),
    Entry::of::<system_one_classifiers::SystemOne>(),
    Entry::of::<llamacpp_classifiers::LlamaCpp>(),
    Entry::of::<mlx_classifiers::Mlx>(),
];

/// Factories for speech-to-speech sessions.
pub(crate) static REALTIME_VENDORS: &[RealtimeEntry] = &[
    RealtimeEntry::of::<bedrock_realtime::Bedrock>(),
    RealtimeEntry::of::<deepgram_realtime::Deepgram>(),
    RealtimeEntry::of::<elevenlabs_realtime::ElevenLabs>(),
    RealtimeEntry::of::<rime_realtime::Rime>(),
    RealtimeEntry::of::<personaplex_realtime::PersonaPlex>(),
    RealtimeEntry::of::<fish_audio_realtime::FishAudio>(),
    RealtimeEntry::of::<soniox_realtime::Soniox>(),
    RealtimeEntry::of::<gemini_realtime::Gemini>(),
    RealtimeEntry::of::<openai_realtime::OpenAI>(),
    RealtimeEntry::of::<xai_realtime::Xai>(),
    RealtimeEntry::of::<qwen_realtime::QwenLive>(),
    RealtimeEntry::of::<openai_live_realtime::OpenAILive>(),
    RealtimeEntry::of::<meta_realtime::Meta>(),
];

/// Local vision providers available to the Python video pipeline.
pub(crate) static VISION_VENDORS: &[VisionEntry] =
    &[VisionEntry::of::<apple_vision::AppleVision>()];

pub(crate) static REMOTE_VISION: &[crate::remote_vision::Entry] = &[
    crate::remote_vision::Entry::of::<openai_vision::OpenAiVision>(),
    crate::remote_vision::Entry::of::<gemini_vision::GeminiVision>(),
];

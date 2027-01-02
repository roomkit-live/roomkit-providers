# Providers

Every provider of this repository, its Python import and its Rust crate. The
Python modules are under `roomkit_providers`. Each module also exports the
provider's configuration, such as `OpenAIConfig` beside `OpenAI`.

- [Language models](#language-models)
- [Images and vision](#images-and-vision)
- [Speech recognition](#speech-recognition)
- [Speech synthesis](#speech-synthesis)
- [Realtime voice](#realtime-voice)
- [Audio pipeline](#audio-pipeline)
- [Voice and conference transports](#voice-and-conference-transports)
- [Video](#video)
- [Messaging](#messaging)
- [Decisions](#decisions)
- [Storage and operations](#storage-and-operations)

Some Python providers need an extra. Install it with the package, for example
`pip install "roomkit-providers[sherpa-onnx]"`.

## Language models

Each is a RoomKit `AIProvider`: pass it to an `AIChannel`. The [Python guide](python.md#in-a-roomkit-agent)
covers configuration, streaming, cancellation and errors.
`available_models()` lists a provider's models without a key or a connection.

| Service | Python | Rust crate |
| --- | --- | --- |
| Amazon Bedrock | `llm.bedrock.Bedrock` | [`openai`](../crates/roomkit-providers-openai/README.md#vercel-ai-gateway-and-bedrock-runtime) |
| Anthropic | `llm.anthropic.Anthropic` | [`anthropic`](../crates/roomkit-providers-anthropic/README.md) |
| Azure OpenAI | `llm.azure.AzureAI` | [`openai`](../crates/roomkit-providers-openai/README.md) |
| Cerebras | `llm.cerebras.Cerebras` | [`openai`](../crates/roomkit-providers-openai/README.md) |
| DeepSeek | `llm.deepseek.DeepSeek` | [`openai`](../crates/roomkit-providers-openai/README.md) |
| Gemini | `llm.gemini.Gemini` | [`gemini`](../crates/roomkit-providers-gemini/README.md) |
| Gemini on Vertex AI | `llm.vertex.GeminiVertex` | [`gemini`](../crates/roomkit-providers-gemini/README.md) |
| Kimi | `llm.kimi.Kimi` | [`openai`](../crates/roomkit-providers-openai/README.md) |
| LiteLLM | `llm.litellm.LiteLLM` | [`openai`](../crates/roomkit-providers-openai/README.md) |
| Meta | `llm.meta.Meta` | [`openai`](../crates/roomkit-providers-openai/README.md) |
| MiniMax | `llm.minimax.MiniMax` | [`openai`](../crates/roomkit-providers-openai/README.md) |
| Mistral | `llm.mistral.Mistral` | [`mistral`](../crates/roomkit-providers-mistral/README.md) |
| OpenAI and compatible servers | `llm.openai.OpenAI` | [`openai`](../crates/roomkit-providers-openai/README.md) |
| OpenRouter | `llm.openrouter.OpenRouter` | [`openai`](../crates/roomkit-providers-openai/README.md) |
| PolarGrid | `llm.polargrid.PolarGrid` | [`polargrid`](../crates/roomkit-providers-polargrid/README.md) |
| Qwen | `llm.qwen.Qwen` | [`openai`](../crates/roomkit-providers-openai/README.md) |
| Vercel AI Gateway | `llm.vercel.Vercel` | [`openai`](../crates/roomkit-providers-openai/README.md#vercel-ai-gateway-and-bedrock-runtime) |
| xAI | `llm.xai.XAI` | [`openai`](../crates/roomkit-providers-openai/README.md) |

These run models on your own machines:

| Engine | Python | Rust crate |
| --- | --- | --- |
| llama.cpp, installed and managed for you | `llm.llamacpp.LlamaCpp` | [`llamacpp`](../crates/roomkit-providers-llamacpp/README.md) |
| Meta Muse Glimmer | `llm.muse_inference.MuseInference` | [`openai`](../crates/roomkit-providers-openai/README.md) |
| Ollama | `llm.ollama.Ollama` | [`ollama`](../crates/roomkit-providers-ollama/README.md) |
| Uzu, in process on Apple silicon | `llm.uzu.Uzu` | [`uzu`](../crates/roomkit-providers-uzu/README.md) |
| vLLM | `llm.vllm.VLLM` | [`openai`](../crates/roomkit-providers-openai/README.md) |

## Images and vision

| Service | Python | Rust crate |
| --- | --- | --- |
| Azure images | `image.azure.AzureImage` | [`openai`](../crates/roomkit-providers-openai/README.md) |
| Gemini images | `image.gemini.GeminiImage` | [`gemini`](../crates/roomkit-providers-gemini/README.md) |
| Meta images | `image.meta.MetaImage` | [`meta`](../crates/roomkit-providers-meta/README.md) |
| OpenAI images | `image.openai.OpenAIImage` | [`openai`](../crates/roomkit-providers-openai/README.md) |
| OpenRouter images | `image.openrouter.OpenRouterImage` | [`openai`](../crates/roomkit-providers-openai/README.md) |
| xAI images | `image.xai.XAIImage` | [`openai`](../crates/roomkit-providers-openai/README.md) |
| Meta video, media understanding and SAM | `media.meta.MetaMedia` | [`meta`](../crates/roomkit-providers-meta/README.md) |
| Frame description with OpenAI or a local server | `vision.openai.OpenAIVision` | [`openai`](../crates/roomkit-providers-openai/README.md) |
| Frame description with Gemini | `vision.gemini.GeminiVision` | [`gemini`](../crates/roomkit-providers-gemini/README.md) |
| Text recognition with Apple Vision | `vision.apple.AppleVisionOCR` | [`apple-vision`](../crates/roomkit-providers-apple-vision/README.md) |

See [image providers](python.md#image-providers) and [vision providers](python.md#vision-providers).

## Speech recognition

| Service | Python | Rust crate |
| --- | --- | --- |
| [Azure MAI](python.md#azure-mai-speech-recognition) | `stt.azure_mai.AzureMAISTTProvider` | [`azure`](../crates/roomkit-providers-azure/README.md) |
| [Deepgram](python.md#deepgram-speech-recognition) | `stt.deepgram.DeepgramSTTProvider` | [`deepgram`](../crates/roomkit-providers-deepgram/README.md) |
| [Gemini, live](python.md#gemini-speech-recognition) | `stt.gemini.GeminiTranscribeProvider` | [`gemini`](../crates/roomkit-providers-gemini/README.md) |
| [Gemini, recordings](python.md#gemini-speech-recognition) | `stt.gemini.GeminiSTTProvider` | [`gemini`](../crates/roomkit-providers-gemini/README.md) |
| [Gradium](python.md#gradium-speech-recognition) | `stt.gradium.GradiumSTTProvider` | [`gradium`](../crates/roomkit-providers-gradium/README.md) |
| Inworld | `stt.inworld.InworldSTTProvider` | [`inworld`](../crates/roomkit-providers-inworld/README.md) |
| [Meta](python.md#meta-speech-recognition) | `stt.meta.MetaSttProvider` | [`meta`](../crates/roomkit-providers-meta/README.md) |
| [Qwen Audio](python.md#qwen-audio-speech) | `stt.qwen_audio.QwenAudioSTTProvider` | [`qwen`](../crates/roomkit-providers-qwen/README.md) |
| [Rime](python.md#rime-speech-recognition) | `stt.rime.RimeSTTProvider` | [`rime`](../crates/roomkit-providers-rime/README.md) |
| [Voxtral](python.md#voxtral-speech-recognition) | `stt.voxtral.VoxtralSTTProvider` | [`mistral`](../crates/roomkit-providers-mistral/README.md) |

These recognize speech on your own machines:

| Engine | Python | Rust crate |
| --- | --- | --- |
| MLX Audio on Apple silicon | `stt.mlx_audio.MLXAudioSTTProvider` | [`mlx-audio`](../crates/roomkit-providers-mlx-audio/README.md) |
| Parakeet, one transcript per speaker (optional build) | `stt.parakeet.ParakeetMultitalkerSTTProvider` | [`nemotron`](../crates/roomkit-providers-nemotron/README.md) |
| [sherpa-onnx](python.md#sherpa-onnx-speech-recognition), extra `sherpa-onnx` | `stt.sherpa_onnx.SherpaOnnxSTTProvider` | [`sherpa-onnx`](../crates/roomkit-providers-sherpa-onnx/README.md) |
| TinyASR | `stt.tinyasr.TinyAsrSTTProvider` | [`tinyasr`](../crates/roomkit-providers-tinyasr/README.md) |
| transcribe.cpp | `stt.transcribe_cpp.TranscribeCppSTTProvider` | [`transcribe-cpp`](../crates/roomkit-providers-transcribe-cpp/README.md) |
| Vosk, for a list of phrases, extra `vosk` | `stt.vosk.VoskSTTProvider` | [`vosk`](../crates/roomkit-providers-vosk/README.md) |

## Speech synthesis

| Service | Python | Rust crate |
| --- | --- | --- |
| Azure Speech | `tts.azure_speech.AzureSpeechTTSProvider` | [`azure`](../crates/roomkit-providers-azure/README.md) |
| ElevenLabs | `tts.elevenlabs.ElevenLabsTTSProvider` | [`elevenlabs`](../crates/roomkit-providers-elevenlabs/README.md) |
| Fish Audio | `tts.fish_audio.FishAudioTTSProvider` | [`fish-audio`](../crates/roomkit-providers-fish-audio/README.md) |
| Fluxions | `tts.fluxions.FluxionsTTSProvider` | [`fluxions`](../crates/roomkit-providers-fluxions/README.md) |
| Gemini | `tts.gemini.GeminiTTSProvider` | [`gemini`](../crates/roomkit-providers-gemini/README.md) |
| Gradium | `tts.gradium.GradiumTTSProvider` | [`gradium`](../crates/roomkit-providers-gradium/README.md) |
| Grok | `tts.grok.GrokTTSProvider` | [`grok`](../crates/roomkit-providers-grok/README.md) |
| [Qwen Audio](python.md#qwen-audio-speech) | `tts.qwen_audio.QwenAudioTTSProvider` | [`qwen`](../crates/roomkit-providers-qwen/README.md) |
| Rime | `tts.rime.RimeTTSProvider` | [`rime`](../crates/roomkit-providers-rime/README.md) |
| Voxtral | `tts.voxtral.VoxtralTTSProvider` | [`mistral`](../crates/roomkit-providers-mistral/README.md) |

`tts.gemini_library.GeminiVoiceLibrary` and `tts.qwen_audio_library.QwenVoiceLibrary`
clone voices from a recording. See [remote speech synthesis](python.md#remote-speech-synthesis).

These speak on your own machines:

| Engine | Python | Rust crate |
| --- | --- | --- |
| NeuTTS Mini, nine languages, extra `neutts` | `tts.neutts.NeuTTSProvider` | [`neutts`](../crates/roomkit-providers-neutts/README.md) |
| Phonon | `tts.phonon.PhononTTSProvider` | [`phonon`](../crates/roomkit-providers-phonon/README.md) |
| Pocket TTS, extra `pocket-tts` | `tts.pocket.PocketTTSProvider` | [`pocket-tts`](../crates/roomkit-providers-pocket-tts/README.md) |
| Qwen3-TTS, extra `qwen-tts` | `tts.qwen3.Qwen3TTSProvider` | Python only |
| sherpa-onnx, extra `sherpa-onnx` | `tts.sherpa_onnx.SherpaOnnxTTSProvider` | [`sherpa-onnx`](../crates/roomkit-providers-sherpa-onnx/README.md) |
| Vui Nano, extra `vui` | `tts.vui.VuiTTSProvider` | Python only |
| ZONOS3 Mini, on its own server | `tts.zonos.ZonosTTSProvider` | [`zonos`](../crates/roomkit-providers-zonos/README.md) |

Some models limit commercial use. Check the license in the engine's README and
[local speech synthesis](python.md#local-speech-synthesis).

## Realtime voice

Speech in, speech out, over one session. Pass the provider to a
`RealtimeVoiceChannel`.

| Service | Python | Rust crate |
| --- | --- | --- |
| [Amazon Nova Sonic](python.md#amazon-nova-25-sonic) | `realtime.bedrock.NovaSonicProvider` | [`bedrock`](../crates/roomkit-providers-bedrock/README.md) |
| [Anam avatars](python.md#prism-personaplex-and-anam), extra `anam` | `anam.AnamRealtimeProvider` | Python only |
| [Deepgram Voice Agent](python.md#deepgram-voice-agent-and-elevenlabs-agents) | `realtime.deepgram.DeepgramAgentProvider` | [`deepgram`](../crates/roomkit-providers-deepgram/README.md) |
| [ElevenLabs Agents](python.md#deepgram-voice-agent-and-elevenlabs-agents) | `realtime.elevenlabs.ElevenLabsRealtimeProvider` | [`elevenlabs`](../crates/roomkit-providers-elevenlabs/README.md) |
| [Fish Audio Realtime](python.md#fish-audio-realtime) | `realtime.fish_audio.FishAudioRealtimeProvider` | [`fish-audio`](../crates/roomkit-providers-fish-audio/README.md) |
| [Gemini Live](python.md#gemini-live-voice) | `realtime.gemini.GeminiLiveProvider` | [`gemini`](../crates/roomkit-providers-gemini/README.md#gemini-live-voice) |
| [GPT-Live](python.md#openai-realtime-and-gpt-live) | `realtime.openai_live.OpenAILiveProvider` | [`openai`](../crates/roomkit-providers-openai/README.md) |
| [Grok Realtime](python.md#grok-realtime-and-qwen-audio-live) | `realtime.xai.XAIRealtimeProvider` | [`openai`](../crates/roomkit-providers-openai/README.md) |
| [Muse Realtime Voice](python.md#muse-realtime-voice) | `realtime.meta.MetaRealtimeProvider` | [`meta`](../crates/roomkit-providers-meta/README.md#muse-realtime-voice) |
| [OpenAI Realtime](python.md#openai-realtime-and-gpt-live) | `realtime.openai.OpenAIRealtimeProvider` | [`openai`](../crates/roomkit-providers-openai/README.md) |
| [PersonaPlex](python.md#prism-personaplex-and-anam) | `realtime.personaplex.PersonaPlexRealtimeProvider` | [`personaplex`](../crates/roomkit-providers-personaplex/README.md) |
| [Qwen Audio Live](python.md#grok-realtime-and-qwen-audio-live) | `realtime.qwen.QwenLiveProvider` | [`openai`](../crates/roomkit-providers-openai/README.md) |
| [Rime Prism](python.md#prism-personaplex-and-anam) | `realtime.rime.RimeRealtimeProvider` | [`rime`](../crates/roomkit-providers-rime/README.md#prism-conversations) |
| Soniox Omnio | `realtime.soniox.SonioxOmnioProvider` | [`soniox`](../crates/roomkit-providers-soniox/README.md) |

`realtime.duplex.DuplexProvider` assembles an experimental full-duplex agent
from a recognizer, a model and a voice of your choice. Its local engine is
[`duplex-cpp`](../crates/roomkit-providers-duplex-cpp/README.md).

## Audio pipeline

Stages of a voice channel, in `roomkit_providers.pipeline`. See the
[audio pipeline](python.md#audio-pipeline) for their extras.

| Stage | Python | Rust crate |
| --- | --- | --- |
| Echo cancellation | `aec.WebRTCAECProvider`, `aec.SpeexAECProvider` | [`local-audio`](../crates/roomkit-providers-local-audio/README.md) |
| Gain control | `agc.WebRTCAGCProvider` | [`agc`](../crates/roomkit-providers-agc/README.md) |
| Noise reduction | `denoiser.SherpaOnnxDenoiserProvider`, `denoiser.RNNoiseDenoiserProvider`, `denoiser.WebRTCNoiseSuppressorProvider`, `denoiser.AICousticsDenoiserProvider` | [`sherpa-onnx`](../crates/roomkit-providers-sherpa-onnx/README.md) |
| Isolation of the nearest voice | Rust only | [`nearfield`](../crates/roomkit-providers-nearfield/README.md) |
| Voice activity | `vad.SherpaOnnxVADProvider` | [`sherpa-onnx`](../crates/roomkit-providers-sherpa-onnx/README.md) |
| End of turn | `turn.SmartTurnDetector` | [`smart-turn`](../crates/roomkit-providers-smart-turn/README.md) |
| Speaker labels | `diarization.SherpaOnnxDiarizationProvider` | [`nemotron`](../crates/roomkit-providers-nemotron/README.md) |
| Wake phrases | `wake.TinyAsrWakeWordDetector`, `wake.SherpaOnnxWakeWordDetector` | [`tinyasr`](../crates/roomkit-providers-tinyasr/README.md), [`sherpa-onnx`](../crates/roomkit-providers-sherpa-onnx/README.md) |

Python and Rust can use different engines for the same stage. For turn detection
by a Fish Audio sidecar, use [`roomkit_providers.realtime.fish_atd.FishAtd`](voice-updates.md).
`python -m roomkit_providers.local_models` and the [`local-models`](../crates/roomkit-providers-local-models/README.md)
crate find and download the weights: see [local model files](python.md#local-model-files).

## Voice and conference transports

The combined Python video backends use the Rust RTP and SIP engines included
in the wheel. The SIP extra supplies Python request objects for invite filters.
Choose the call transport independently of the speech model. The SIP extra
includes RTP. Use standalone RTP when a gateway already handles signaling.
The Rust Twilio and Buzz crates handle messaging.

| Transport | Python | Rust crate |
| --- | --- | --- |
| [Microphone and speakers](python.md#local-microphone-and-speakers), extra `local-audio` | `local_audio.LocalAudioBackend` | [`local-audio`](../crates/roomkit-providers-local-audio/README.md) |
| [WebRTC calls](python.md#browser-calls), extra `fastrtc` | `voice.FastRTCVoiceBackend`, `voice.FastRTCVideoBackend`, `voice.FastRTCRealtimeTransport` | [`webrtc`](../crates/roomkit-providers-webrtc/README.md) |
| [WebSocket audio](python.md#voice-transports), extra `websocket` | `voice.WebSocketRealtimeTransport` | [`websocket`](../crates/roomkit-providers-websocket/README.md) |
| [SIP calls](python.md#check-a-sip-call-locally), extra `sip` | `voice.SIPVoiceBackend`, `voice.SIPVideoBackend`, `voice.SIPRealtimeTransport` | [Direct calls and PBX registration](../crates/roomkit-providers-rtp/README.md#sip-calls) with the `sip` feature. [Realtime audio](../crates/roomkit-providers-rtp/README.md#realtime-voice) in both languages. [Incoming SIP video](../crates/roomkit-providers-rtp/README.md#receiving-sip-video) in both languages |
| [Standalone RTP](python.md#voice-transports), extra `rtp` | `voice.RTPVoiceBackend`, `voice.RTPVideoBackend` | [`rtp`](../crates/roomkit-providers-rtp/README.md) for audio and [H.264 video](../crates/roomkit-providers-rtp/README.md#standalone-video) |
| [Twilio Media Streams](python.md#voice-transports) | `voice.TwilioWebSocketBackend` | Python only |
| [WebTransport](python.md#voice-transports), extra `webtransport` | `voice.WebTransportBackend` | Python only |
| [Buzz huddles](python.md#voice-transports), extra `buzz` | `voice.BuzzHuddleBackend` | Python only |
| [LiveKit conferences](python.md#conferences-and-event-sources), extra `livekit` | `conference.LiveKitConferenceBackend` | [`livekit`](../crates/roomkit-providers-livekit/README.md) |

## Video

The Rust WebRTC backend receives [screen shares from a browser](../crates/roomkit-providers-webrtc/README.md#screen-sharing).
Local screen capture reads the host's display.

| Task | Python | Rust crate |
| --- | --- | --- |
| [Webcam](python.md#continuous-video-capture), extra `local-video` | `video.LocalVideoBackend` | [`local-video`](../crates/roomkit-providers-local-video/README.md) |
| [Local screen capture](python.md#continuous-video-capture), extra `screen-capture` | `video.ScreenCaptureBackend` | Python only |
| [WebSocket video](python.md#browser-video), extra `websocket-video` | `video.WebSocketVideoBackend` | Python only |
| [Codecs and recording](python.md#video-codecs-and-recording) | `video.PyAVMediaRecorder`, `video.OpenCVVideoRecorder` | [`ffmpeg`](../crates/roomkit-providers-ffmpeg/README.md) |
| [Overlays and subtitles](python.md#video-filters-and-subtitles) | `video.TextOverlayRenderer`, `video.subtitle_overlay` | [`overlay`](../crates/roomkit-providers-overlay/README.md) |
| [Object detection](python.md#video-filters-and-subtitles) | `video.YOLODetectorFilter` | [`object-detection`](../crates/roomkit-providers-object-detection/README.md) |
| [Avatars](python.md#video-avatars) | `video.MuseTalkAvatarProvider`, `video.WebSocketAvatarProvider` | Python only |

## Messaging

| Service | Python | Rust crate |
| --- | --- | --- |
| [Buzz](python.md#buzz-provider) | `buzz.relay.Buzz`, `buzz.relay.BuzzRelay` | [`buzz`](../crates/roomkit-providers-buzz/README.md) |
| [Discord](python.md#discord-provider) | `discord.bot.DiscordBot`, `discord.bot.DiscordGateway` | [`discord`](../crates/roomkit-providers-discord/README.md) |
| [Email with Elastic Email](python.md#email-providers) | `email.elasticemail.ElasticEmail` | [`elasticemail`](../crates/roomkit-providers-elasticemail/README.md) |
| [Email with SendGrid](python.md#email-providers) | `email.sendgrid.SendGrid` | [`sendgrid`](../crates/roomkit-providers-sendgrid/README.md) |
| [Facebook Messenger](python.md#messenger-provider) | `messenger.facebook.FacebookMessenger` | [`messenger`](../crates/roomkit-providers-messenger/README.md) |
| [HTTP webhooks](python.md#http-webhook-provider) | `http.webhook.WebhookHTTP` | [`webhook`](../crates/roomkit-providers-webhook/README.md) |
| [Microsoft Teams](python.md#teams-provider) | `teams.botframework.BotFrameworkTeams` | [`teams`](../crates/roomkit-providers-teams/README.md) |
| [RCS with Telnyx](python.md#rcs-providers) | `rcs.telnyx.TelnyxRCS` | [`telnyx`](../crates/roomkit-providers-telnyx/README.md) |
| [RCS with Twilio](python.md#rcs-providers) | `rcs.twilio.TwilioRCS` | [`twilio`](../crates/roomkit-providers-twilio/README.md) |
| [SMS with Sinch](python.md#sms-providers) | `sms.sinch.SinchSMS` | [`sinch`](../crates/roomkit-providers-sinch/README.md) |
| [SMS with Telnyx](python.md#sms-providers) | `sms.telnyx.TelnyxSMS` | [`telnyx`](../crates/roomkit-providers-telnyx/README.md) |
| [SMS with Twilio](python.md#sms-providers) | `sms.twilio.TwilioSMS` | [`twilio`](../crates/roomkit-providers-twilio/README.md) |
| [SMS with VoiceMeUp](python.md#sms-providers) | `sms.voicemeup.VoiceMeUpSMS` | [`voicemeup`](../crates/roomkit-providers-voicemeup/README.md) |
| [Telegram](python.md#telegram-provider) | `telegram.botapi.TelegramBot` | [`telegram`](../crates/roomkit-providers-telegram/README.md) |
| WhatsApp through Twilio | `whatsapp.twilio.TwilioWhatsApp` | [`twilio`](../crates/roomkit-providers-twilio/README.md) |
| [WhatsApp Personal](whatsapp-personal/python.md), experimental and unofficial | `whatsapp.personal.WhatsAppDevice` | [`whatsapp-personal`](../crates/roomkit-providers-whatsapp-personal/README.md) |

In Rust, each provider plugs into the matching channel of RoomKit's core:
`sms_channel`, `rcs_channel`, `email_channel`, `messenger_channel`,
`teams_channel`, `telegram_channel`, `discord_channel`, `buzz_channel` or
`http_channel`.

`sources.SSESource` and `sources.WebSocketSource` bring the events of other
systems into a room. See [event sources](python.md#conferences-and-event-sources).

## Decisions

Classifiers answer yes or no, pick an option or give a score, for example to
decide whether an agent should speak. [Decision classifiers](classifiers.md)
explains how to choose and test one.

| Service or engine | Python | Rust crate |
| --- | --- | --- |
| Gemini | `classifiers.gemini.GeminiClassifier` | [`gemini`](../crates/roomkit-providers-gemini/README.md) |
| Jev | `classifiers.jev.JevClassifier` | [`jev`](../crates/roomkit-providers-jev/README.md) |
| llama.cpp, local | `classifiers.llamacpp.LlamaCppClassifier` | [`llamacpp`](../crates/roomkit-providers-llamacpp/README.md) |
| MLX on Apple silicon, local | `classifiers.mlx.MLXClassifier` | [`mlx`](../crates/roomkit-providers-mlx/README.md) |
| OpenAI | `classifiers.openai.OpenAIClassifier` | [`openai`](../crates/roomkit-providers-openai/README.md) |
| System One | `classifiers.system_one.SystemOneClassifier` | [`system-one`](../crates/roomkit-providers-system-one/README.md) |

## Storage and operations

| Task | Python | Rust crate |
| --- | --- | --- |
| [Conversations in SQLite](storage.md#sqlite-conversation-storage) | `store.SQLiteStore` | [`sqlite`](../crates/roomkit-providers-sqlite/README.md) |
| [Conversations, locks and search in PostgreSQL](storage.md#postgresql-storage-locks-and-search) | `store.PostgresStore`, `store.PostgresAdvisoryLockManager`, `knowledge.PostgresKnowledgeSource` | [`postgres`](../crates/roomkit-providers-postgres/README.md) |
| [Turns, delivery, status and events in Redis](storage.md#redis-infrastructure) | `turns.RedisTurnBackend`, `delivery.RedisDeliveryBackend`, `orchestration.RedisStatusBackend`, `realtime.RedisRealtimeBackend` | [`redis`](../crates/roomkit-providers-redis/README.md) |
| [Traces and metrics](python.md#tracing-and-profiling) | `telemetry.OpenTelemetryProvider` | [`opentelemetry`](../crates/roomkit-providers-opentelemetry/README.md) |
| [CPU profiles](python.md#tracing-and-profiling) | `telemetry.PyroscopeProfiler` | [`pyroscope`](../crates/roomkit-providers-pyroscope/README.md) |
| [Audio monitoring](python.md#audio-telemetry) | `audio_telemetry.AudioTelemetry` | [`audio-telemetry`](../crates/roomkit-providers-audio-telemetry/README.md) |
| [Terminal console](python.md#terminal-consoles), extra `console` | `console.RoomKitConsole` | [`console`](../crates/roomkit-providers-console/README.md) |

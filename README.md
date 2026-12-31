# RoomKit Providers

**AI, messaging, voice and video providers for RoomKit, written in Rust.**

[![CI](https://github.com/roomkit-live/roomkit-providers/actions/workflows/ci.yml/badge.svg)](https://github.com/roomkit-live/roomkit-providers/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](https://github.com/roomkit-live/roomkit-providers/blob/main/LICENSE)
[![MSRV: 1.94.1](https://img.shields.io/badge/MSRV-1.94.1-orange.svg)](https://github.com/roomkit-live/roomkit-providers/blob/main/Cargo.toml)

RoomKit Providers is where the clients of model services live for the
[RoomKit](https://github.com/roomkit-live/roomkit) ecosystem: one
implementation per service, written once in Rust, for RoomKit's Rust core
and, behind a Python binding, for RoomKit's Python.

**[Python and Rust examples](https://github.com/roomkit-live/roomkit-examples)** · [Browse Providers examples](examples/README.md)

For commands below, clone `roomkit-examples` alongside this checkout and run
them from the root of `roomkit-providers`. The catalogue also works on its own.

Install the [Python package](https://pypi.org/project/roomkit-providers/) on CPython
3.12 or later. One package includes the providers and their shared native extension.

```sh
python -m pip install roomkit-providers==0.33.0
```

Version 0.3.0 loads chat providers without importing the SDK's vendor modules.
For example, use `from roomkit_providers.llm.openai import OpenAI, OpenAIConfig`.
Existing applications can still pass matching configuration objects from RoomKit.

See the [Python guide](https://github.com/roomkit-live/roomkit-providers/blob/main/guide/python.md)
for examples and the [changelog](https://github.com/roomkit-live/roomkit-providers/blob/main/CHANGELOG.md)
for release notes.

For [LiveKit conferences and inbound events](guide/python.md#conferences-and-event-sources),
use `roomkit_providers.conference` and `roomkit_providers.sources`. Install
`roomkit-providers[livekit]` for LiveKit and `roomkit-providers[websocket]`
for WebSocket events or realtime voice. SSE needs only the base package.

For [local microphone capture and playback](guide/python.md#local-microphone-and-speakers),
install `roomkit-providers[local-audio]` and import `LocalAudioBackend` and
`LocalMicSource` from `roomkit_providers.local_audio`.
For [browser calls](guide/python.md#browser-calls), install
`roomkit-providers[fastrtc]`. For phone calls, see the
[Python voice transports](guide/python.md#voice-transports).

The [voice integration guide](guide/voice-updates.md) covers Deepgram Flux and Nova,
Inworld STT, Soniox Omnio, local Fish Audio, Voxtral, ElevenLabs and AssemblyAI Gemma.
It lists the Python and Rust interfaces and the models that need a local server.

For [audio telemetry](crates/roomkit-providers-audio-telemetry/README.md), send an authorized PCM track from any backend to an HTTP audio/L16 receiver in Rust or Python.

On macOS, [Apple Vision OCR](https://github.com/roomkit-live/roomkit-providers/blob/main/guide/python.md#apple-vision-ocr)
reads text and its location from selected video frames on the device.

For [Amazon Nova 2.5 Sonic](guide/python.md#amazon-nova-25-sonic), import
`NovaSonicConfig` and `NovaSonicProvider` from `roomkit_providers.realtime.bedrock`.
The bidirectional voice stream uses AWS credentials and supports French voices.

For [Gemini speech recognition](guide/python.md#gemini-speech-recognition),
use `GeminiTranscribeProvider` for live captions or `GeminiSTTProvider`
for recordings. Both are in `roomkit_providers.stt.gemini`.

For [Deepgram Voice Agent and ElevenLabs Agents](guide/python.md#deepgram-voice-agent-and-elevenlabs-agents),
use `roomkit_providers.realtime.deepgram` or `roomkit_providers.realtime.elevenlabs`.

For [Grok Realtime and Qwen Audio Live](guide/python.md#grok-realtime-and-qwen-audio-live),
use `roomkit_providers.realtime.xai` or `roomkit_providers.realtime.qwen`.
Qwen Audio Live runs `qwen-audio-4-live` by default.

For [OpenAI Realtime and GPT-Live](guide/python.md#openai-realtime-and-gpt-live),
use `roomkit_providers.realtime.openai` for turn-taking or
`roomkit_providers.realtime.openai_live` for full-duplex speech.

For [Gemini Live voice in Python](https://github.com/roomkit-live/roomkit-providers/blob/main/guide/python.md#gemini-live-voice),
import `GeminiLiveConfig` and `GeminiLiveProvider` from `roomkit_providers.realtime.gemini`.
The Python provider defaults to `gemini-live-1`. Choose `gemini-live-duplex-1` for overlapping speech.

For [decision classifiers](#decision-classifiers), see the Rust and Python
examples for [System One and the NVIDIA API](crates/roomkit-providers-system-one/README.md)
or [local Nemotron with MLX on Apple silicon](crates/roomkit-providers-mlx/README.md).

The `roomkit-providers` package includes [WhatsApp Personal](https://github.com/roomkit-live/roomkit-providers/blob/main/guide/whatsapp-personal/python.md).
Import `WhatsAppDevice` from `roomkit_providers.whatsapp.personal` to link a
test device by QR code or [unlink it](guide/whatsapp-personal/python.md#unlink-a-device)
to switch accounts. The [Rust provider](crates/roomkit-providers-whatsapp-personal/README.md)
supports [audio calls](guide/whatsapp-personal/python.md#incoming-audio-calls),
[direct video calls](guide/whatsapp-personal/python.md#direct-video-calls)
and [two-way text](guide/whatsapp-personal/python.md#text-in-roomkit).
RoomKit Assistant supports calls and [approved private sends](guide/whatsapp-personal/python.md#send-from-roomkit-assistant).
The client is experimental and unofficial.

For local GGUF inference, the [managed llama.cpp provider](crates/roomkit-providers-llamacpp/README.md)
installs the pinned server or runs an explicit binary. In Python, import
`LlamaCpp` and `LlamaCppConfig` from `roomkit_providers.llm.llamacpp`.

On Apple Silicon with macOS 27 or later, the [Uzu provider](crates/roomkit-providers-uzu/README.md)
runs Qwen in process. Linux source builds can enable the experimental Vulkan backend. Select Qwen4 with `Uzu(UzuConfig(model="trymirai/Qwen4-35B-A3B-M"))`.
RoomKit downloads the weights on first use and reuses them offline by default.
To manage installations explicitly, set `download_missing=False`. The example below
uses the default model and installs only the revision returned by the registry.

```python
from roomkit_providers.llm.uzu import Uzu, UzuConfig

async def install_default_model():
    config = UzuConfig(download_missing=False, persist_kv_cache=False)
    provider = Uzu(config)
    try:
        models = await provider.managed_models()
        model = next(m for m in models if m.id == config.model)
        if not model.installed:
            await provider.install_model(model.id, model.revision, progress=print)
        return await provider.prepare_model()
    finally:
        await provider.close()
```

Progress reports received and total bytes. The total can be zero until the file list
arrives. Cancel the installation task to pause it and call `install_model` again
to resume. After closing any sessions using the model, use
`await provider.remove_model(model.id, model.revision)` on an open provider
to remove its files. A changed revision requires a fresh catalogue lookup.

[Meta Muse](crates/roomkit-providers-meta/README.md) includes hosted Ember 1.1,
local Glimmer 1.5, Image 2.0, resumable Video 2.0 jobs, media understanding,
SAM 3.1 output, transcription and realtime voice. Use the Python modules under
`roomkit_providers` or the Rust crate `roomkit_providers_meta`.

[Amazon Ergo 1.0](guide/python.md#amazon-ergo-on-vercel-and-bedrock) is available
through `Vercel` and `VercelConfig` from `roomkit_providers.llm.vercel` or
directly through `Bedrock` and `BedrockConfig` from `roomkit_providers.llm.bedrock`.
Both support Chat Completions, streaming and tools. Rust users can import
[the same providers](crates/roomkit-providers-openai/README.md#vercel-ai-gateway-and-bedrock-runtime)
from `roomkit_providers_openai`.

DeepSeek, Kimi, MiniMax, xAI, Cerebras, Qwen, Meta, OpenRouter, LiteLLM, Azure
and vLLM are in Python too, each in its module of `roomkit_providers.llm`:
`DeepSeek` and `DeepSeekConfig` from `.deepseek`, `Kimi` and `KimiConfig`
from `.kimi`, `MiniMax` and `MiniMaxConfig` from `.minimax`, `XAI` and
`XAIConfig` from `.xai`, `Cerebras` and `CerebrasConfig` from `.cerebras`,
`Qwen` and `QwenConfig` from `.qwen`, `Meta` and `MetaConfig` from `.meta`,
`OpenRouter` and `OpenRouterConfig` from `.openrouter`, `LiteLLM` and
`LiteLLMConfig` from `.litellm`, `AzureAI` and `AzureAIConfig` from
`.azure`, `VLLM` and `VLLMConfig` from `.vllm` (in place of RoomKit's
`create_vllm_provider`). Each takes RoomKit's own configuration of the
vendor as well.

Gemini, on Google's Developer API, is in Python too: `Gemini` and
`GeminiConfig` from `roomkit_providers.llm.gemini`, in place of RoomKit's
`GeminiAIProvider`. It takes RoomKit's own `GeminiConfig` as well.

Gemini on Vertex AI is in Python too: `GeminiVertex` and `GeminiVertexConfig`
from `roomkit_providers.llm.vertex`, in place of RoomKit's
`GeminiVertexProvider`, as a key file's service account or as
Application Default Credentials, a borrowed account too. It takes RoomKit's
own `GeminiVertexConfig` as well.

Mistral, on its chat completions, is in Python too: `Mistral` and
`MistralConfig` from `roomkit_providers.llm.mistral`, in place of RoomKit's
`MistralAIProvider`. It takes RoomKit's own `MistralConfig` as well.

Ollama, on its native API, is in Python too: `Ollama` and `OllamaConfig`
from `roomkit_providers.llm.ollama`, in place of RoomKit's
`OllamaAIProvider`. It takes RoomKit's own `OllamaConfig` as well.

The image providers (RFC §25) live in `roomkit_providers.image`. Import
`OpenAIImage`, `AzureImage`, `GeminiImage`, `OpenRouterImage`, `MetaImage` or
`XAIImage` from the corresponding vendor module. Each accepts its own
configuration or the SDK equivalent. Azure uses a deployment name as the
model. Paid generations and edits never retry automatically.

```python
from roomkit_providers.image.azure import AzureImage, AzureImageConfig
from roomkit_providers.vision.openai import OpenAIVision, OpenAIVisionConfig

images = AzureImage(AzureImageConfig(api_key=key, azure_endpoint=endpoint, model=deployment))
vision = OpenAIVision(OpenAIVisionConfig(base_url=local_url, model=local_model))
```

`OpenAIVision` and `GeminiVision` implement RoomKit’s single-frame vision
contract. Call `await vision.analyze_frame(frame, prompt="Read the sign")`
and close the session with `await vision.close()`. Both bindings encode raw RGB24
and BGR24 frames as JPEG in Rust and support structured descriptions.
Decode video packets into pixel frames before requesting a description.

To supply your own HTTP policy, use `transport=` with a trusted
`httpx2.AsyncBaseTransport` in Python or `with_transport` in Rust. The
transport sees credentials and media. Parallel generation requests share
the transport for the lifetime of the provider.

The email providers (RFC Appendix A.2) are in Rust and in Python, each in its
module of `roomkit_providers.email`: `SendGrid` and `SendGridConfig` from
`.sendgrid`, in place of RoomKit's `SendGridProvider`, and `ElasticEmail` and
`ElasticEmailConfig` from `.elasticemail`, in place of RoomKit's
`ElasticEmailProvider`. Each takes RoomKit's own configuration as well, and
is the provider of RoomKit's `EmailChannel`; in Rust, each is the core's
`EmailProvider`, the provider of its `email_channel`.

The SMS providers (RFC Appendix A.1) are in Rust and in Python, each in its
module of `roomkit_providers.sms`: `TwilioSMS`, `SinchSMS`, `TelnyxSMS` and
`VoiceMeUpSMS` with their configurations, in place of RoomKit's
`TwilioSMSProvider`, `SinchSMSProvider`, `TelnyxSMSProvider` and
`VoiceMeUpSMSProvider`, beside their webhook's readers
(`parse_<vendor>_webhook`, `extract_<vendor>_meta`) and `extract_sms_meta`.
Each takes RoomKit's own configuration as well, and is the provider of
RoomKit's `SMSChannel`; in Rust, `TwilioSms`, `SinchSms`, `TelnyxSms` and
`VoiceMeUpSms` are each the core's `SmsProvider`, the provider of its
`sms_channel`.

The RCS providers (RFC Appendix A.7) are in Rust and in Python, each in its
module of `roomkit_providers.rcs`: `TwilioRCS` and `TelnyxRCS` with their
configurations, in place of RoomKit's `TwilioRCSProvider` and
`TelnyxRCSProvider`, beside their webhook's readers
(`parse_<vendor>_rcs_webhook`). Each takes RoomKit's own configuration as
well, and is the provider of RoomKit's `RCSChannel`; in Rust, `TwilioRcs`
and `TelnyxRcs` are each the core's `RcsProvider`, the provider of its
`rcs_channel`, in the Twilio and Telnyx crates.

The Messenger provider (RFC Appendix A.5) is in Rust and in Python:
`FacebookMessenger` and `MessengerConfig` from
`roomkit_providers.messenger.facebook`, in place of RoomKit's
`FacebookMessengerProvider`, beside `parse_messenger_webhook`. It takes
RoomKit's own configuration as well, and is the provider of RoomKit's
`MessengerChannel`; in Rust, `FacebookMessenger` is the core's
`MessengerProvider`, the provider of its `messenger_channel`.

The Teams provider (RFC Appendix A.6) is in Rust and in Python:
`BotFrameworkTeams` and `TeamsConfig` from
`roomkit_providers.teams.botframework`, in place of RoomKit's
`BotFrameworkTeamsProvider`, without botbuilder, beside the readers of an
activity (`parse_teams_webhook`, `parse_teams_activity`, `is_bot_added`,
`parse_teams_reactions`). The bot's token is roomkit-auth's Microsoft Entra
identity. Import `TeamsMember`, `ConversationReferenceStore` and
`InMemoryConversationReferenceStore` from `roomkit_providers.teams`.
The bot keeps references in memory by default. Pass an application store
with `conversation_store=` to retain them across restarts. The bot edits and
deletes an activity it sent by the id Teams gave it (`updateActivity`,
`deleteActivity`), so a Teams channel on it declares edits and deletes. In
Rust, `BotFrameworkTeams` is the core's `TeamsProvider`, the provider of its
`teams_channel`.

The Telegram provider (RFC Appendix A.13) is in Rust and in Python:
`TelegramBot`, `TelegramBotAPI` and `TelegramConfig` from
`roomkit_providers.telegram.botapi`, in place of RoomKit's
`TelegramBotProvider` and `TelegramBotAPI`, beside the readers of a
webhook (`parse_telegram_webhook`, `parse_telegram_message`,
`parse_telegram_update`, `parse_telegram_callback`, `entity_text`,
`mentions_bot`). Its Markdown rendering is telegramify-markdown's, ported
to Rust. It edits and deletes a message it sent by the id Telegram gave it
(`editMessageText`, `deleteMessage`, `deleteMessages`), so a Telegram
channel on it declares edits and deletes. In Rust, `TelegramBot` is the
core's `TelegramProvider`, the provider of its `telegram_channel`.

For WhatsApp through Twilio, use `TwilioWhatsApp` and
`parse_twilio_whatsapp_webhook` from `roomkit_providers.whatsapp.twilio`
in Python or the Twilio crate in Rust. Reuse the SMS `TwilioConfig`.

The generic HTTP webhook provider is in Rust and in Python: `WebhookHTTP`
and `HTTPProviderConfig` from `roomkit_providers.http.webhook`, in place of
RoomKit's `WebhookHTTPProvider`, beside `parse_http_webhook`. It takes
RoomKit's own configuration as well, is the provider of RoomKit's
`HTTPChannel`, and a subclass shapes what it sends by overriding
`build_payload` and `build_headers`, as it does RoomKit's. In Rust,
`WebhookHttp` is the core's `HttpProvider`, the provider of its
`http_channel`. Use `transport=` in Python or `with_transport` in Rust to
supply an application-controlled HTTP transport.

The Discord bot provider and its gateway are in Rust and in Python:
`DiscordBot`, `DiscordGateway` and `DiscordConfig` from
`roomkit_providers.discord.bot`, in place of RoomKit's `DiscordBotProvider`
and `DiscordGatewaySource`, without discord.py, beside
`parse_discord_message` and `default_message_parser`. The gateway is a
RoomKit source, and the bot the provider of RoomKit's `DiscordChannel`;
each takes RoomKit's own configuration as well. No `discord.Client` is
held: a host's own parser is handed the package's `DiscordMessage`. In
Rust, `DiscordBot` is the core's `DiscordProvider`, the provider of its
`discord_channel`.

The Buzz relay source and its provider are in Rust and in Python:
`BuzzRelay`, `Buzz` and `BuzzConfig` from `roomkit_providers.buzz.relay`,
in place of RoomKit's `BuzzRelaySource` and `BuzzProvider`, without
buzzkit, beside `parse_buzz_event`, `parse_buzz_reaction` and
`default_message_parser`. Use `BuzzAgent` and `BuzzAgentStopCause` from
`roomkit_providers.buzz.agent` to run a Python application. Pass the relay
to the agent before attaching it. The runner attaches each source, handles
owner shutdown and closes the kit when it exits.

```python
from roomkit_providers.buzz.agent import BuzzAgent
from roomkit_providers.buzz.relay import Buzz, BuzzRelay
from roomkit.channels import BuzzChannel

async def run(kit, relay: BuzzRelay):
    kit.register_channel(BuzzChannel(relay.channel_id, provider=Buzz(relay)))
    return await BuzzAgent(kit, [relay]).run()
```

Use `Buzz` for posts. For huddles, import `huddle_announcement_parser`
and `KIND_HUDDLE_STARTED` from `roomkit_providers.voice`.

PolarGrid, on the chat completions of its edges, is in Python too:
`PolarGrid` and `PolarGridConfig` from `roomkit_providers.llm.polargrid`, in
place of RoomKit's `PolarGridAIProvider`. It takes RoomKit's own
`PolarGridConfig` as well. Use `PolarGrid.available_regions()` for the offline
catalog and `await client.connected_region()` for the edge serving this client.

OpenAI and eleven compatible chat clients accept a trusted HTTP transport.
See [Python transport configuration](guide/python.md#what-a-roomkit-user-sees-differently) and the
[Rust example](crates/roomkit-providers-openai/README.md).

## Goals

- **One implementation per provider.** A provider's wire format, streaming,
  retries and failures are written once, in Rust.
- **What a provider is stays in the core.** The request, its messages and
  tools, the response, the events of a streamed answer, typed failures and
  the model metadata type are RoomKit's. A provider here implements RoomKit's
  provider trait in Rust and is a RoomKit `AIProvider` in Python. This
  repository defines none of it.
- **The core is tied to no vendor.** A vendor's code lives here, so that
  RoomKit's cores name none.
- **The host stays in control.** Endpoints, credentials, timeouts and limits
  are explicit host configuration. A provider writes no credential into a
  log, a `Debug` form or a result, and removes from an error's text a
  credential of 8 characters or more that a server sends back, as it is, as
  a URL writes it or as the error's own code writes it again; its README
  states the limits.

Section numbers in the code and its documentation (`RFC §6.7`) refer to the
[RoomKit RFC](https://github.com/roomkit-live/roomkit-specs).

## Planned

In this order:

1. a provider for OpenAI-compatible Chat Completions endpoints,
   `roomkit-providers-openai`: written, not released. It answers a request
   whole or as a stream and lists its endpoint's models, replaying the cases
   captured on RoomKit's Python provider;
2. a Python package holding the same implementation behind a native
   extension, `roomkit-providers`, for Linux x86_64 and arm64, and macOS arm64.
   A provider is a RoomKit `AIProvider`, and what translates between RoomKit
   and the contract is written once for every provider ([Python](#python));
3. a provider for Anthropic's Messages API,
   `roomkit-providers-anthropic`, in Rust and in the
   Python package, which it joined with no change to what every provider
   shares there. It replays the cases captured on RoomKit's Python
   provider, and is written on the HTTP client the OpenAI provider is
   written on, `roomkit-providers-client`: a provider crate holds its wire
   and nothing else;
4. the other providers of language models, then the other kinds of
   provider;
5. RoomKit's implementations, in Python and in Rust, depending on the
   contract and on no vendor.

Items 5 and 6 are not started.

## Python

For local speech synthesis, import `PhononTTSProvider` and `PhononTTSConfig` from
`roomkit_providers.tts.phonon`. [Phonon](crates/roomkit-providers-phonon/README.md)
runs on the CPU and reuses RoomKit Assistant's French and English downloads.

For local speech in nine languages, import `NeuTTSProvider` and
`NeuTTSConfig` from `roomkit_providers.tts.neutts`.
[NeuTTS Mini](crates/roomkit-providers-neutts/README.md) needs Neuphonic's
package and model, whose license limits commercial use.

To use voices from a running [ZONOS3 Mini server](crates/roomkit-providers-zonos/README.md),
import `ZonosTTSProvider` and `ZonosTTSConfig` from `roomkit_providers.tts.zonos`.

For [local speech recognition](guide/python.md#sherpa-onnx-speech-recognition),
install `roomkit-providers[sherpa-onnx]` and import `SherpaOnnxSTTConfig`
and `SherpaOnnxSTTProvider` from `roomkit_providers.stt.sherpa_onnx`.
One recognizer supports streaming transducers or offline Parakeet TDT,
Whisper and Moonshine v2, depending on the selected export.

For [speaker identification and wake phrases](guide/python.md#audio-pipeline),
install `roomkit-providers[sherpa-pipeline]`. Python exposes these local
adapters in `roomkit_providers.pipeline.diarization` and
`roomkit_providers.pipeline.wake`. For wake phrases on weights that allow
commercial use, choose [TinyASR](crates/roomkit-providers-tinyasr/README.md)
in the same module. It needs no extra.

[Azure MAI STT](crates/roomkit-providers-azure/README.md) streams speech to
Microsoft Foundry with local turn detection in [Python](guide/python.md#azure-mai-speech-recognition) and Rust.

[Rime Prism](crates/roomkit-providers-rime/README.md#prism-conversations) and
[PersonaPlex](crates/roomkit-providers-personaplex/README.md) support realtime
speech in Rust and Python. The [Python guide](guide/python.md#prism-personaplex-and-anam)
also covers the optional Anam WebRTC and avatar adapters.

For [video codecs and recording](guide/python.md#video-codecs-and-recording),
install `roomkit-providers[video]` for PyAV or `roomkit-providers[local-video]`
for OpenCV and import the adapters from `roomkit_providers.video`.

[Rime STT](crates/roomkit-providers-rime/README.md) accepts a language hint or
detects the language for each utterance. See the [Python example](guide/python.md#rime-speech-recognition).

[Qwen Audio](crates/roomkit-providers-qwen/README.md) recognizes live speech and
recordings, speaks incremental text and clones voices on QwenCloud. See the
[Python example](guide/python.md#qwen-audio-speech).

For hosted [Voxtral speech recognition](guide/python.md#voxtral-speech-recognition),
import `VoxtralSTTConfig` and `VoxtralSTTProvider` from
`roomkit_providers.stt.voxtral`. Use the same provider for live audio and files.

For hosted [Gradium speech recognition](guide/python.md#gradium-speech-recognition),
import `GradiumSTTConfig` and `GradiumSTTProvider` from
`roomkit_providers.stt.gradium`. The native client can keep a single
connection across multiple turns.

For embedded speech recognition in Rust and Python, use
[transcribe.cpp](crates/roomkit-providers-transcribe-cpp/README.md) with a
local Cohere Transcribe 2 or Nano GGUF. Import `TranscribeCppSTTProvider`
from `roomkit_providers.stt.transcribe_cpp`. CPU is built in, Metal is
enabled on Apple silicon and Vulkan is optional on Linux and Windows.

For local speech recognition on Apple silicon, import `MLXAudioSTTProvider`
from `roomkit_providers.stt.mlx_audio`. The [MLX Audio guide](crates/roomkit-providers-mlx-audio/README.md)
covers Cohere Transcribe 2 and Nano, the isolated interpreter and automatic
live previews in RoomKit's voice channel with local voice activity detection.

For speaker labels, the optional `parakeet` build exposes `ParakeetMultitalkerSTTProvider`. See [per-speaker microphone transcription](crates/roomkit-providers-nemotron/README.md#python) for the models and voice channel setup.

The Python package holds the same providers behind a native extension,
OpenAI's and Anthropic's, for RoomKit on CPython 3.12 or newer. A provider
is a RoomKit
`AIProvider`: it takes an `AIContext`, gives RoomKit's models and raises
RoomKit's `ProviderError`, and an AI channel takes it as it takes RoomKit's
own:

```python
from roomkit import AIChannel
from roomkit_providers.llm.openai import OpenAI, OpenAIConfig

config = OpenAIConfig(
    api_key="placeholder-not-a-key",
    model="local-model",
    base_url="http://localhost:11434/v1",
)
assistant = AIChannel("assistant", provider=OpenAI(config))
```

The providers are filed by kind, then by vendor, each class named for its
vendor. For a local build, `make python-wheel` builds the wheel from this
repository. The [Python guide](guide/python.md) says how to install it, how
to switch a RoomKit agent to it, what the provider holds, how a call is
cancelled and how it fails, and where it differs from RoomKit's own
provider.

## SQLite conversation storage

The Python adapter runs the Rust SQLite store in process. It requires a
RoomKit SDK that exports `roomkit.store.written`. Other providers still work
with the package's minimum SDK version.

```python
import asyncio

from roomkit.models import Room
from roomkit_providers.store import SQLiteStore


async def main() -> None:
    store = SQLiteStore(":memory:")
    try:
        await store.create_room(Room(id="demo"))
        print(await store.get_room("demo"))
    finally:
        await store.close()


asyncio.run(main())
```

Pass a file path to persist conversations across restarts. Close the previous
store before opening the file with another SQLite driver. The native store
opens schema 14 and upgrades versions 12 and 13 on first use. Back up older
files and migrate them with the SDK's Python store before switching drivers.
Unsupported versions raise `SQLiteSchemaError`.

## PostgreSQL storage, locks and search

Use `roomkit_providers.store.PostgresStore` with an SDK that exports
`roomkit.store.written`. The native provider owns its connection pool.
Pass a PostgreSQL URL or omit it to read the libpq-style `PG*` settings.
The driver and its [connection options](crates/roomkit-providers-postgres/README.md)
run in process. The provider does not require asyncpg.

```python
import asyncio
import os

from roomkit_providers.store import PostgresStore


async def main() -> None:
    store = PostgresStore(os.environ["DATABASE_URL"])
    try:
        await store.init(min_size=1, max_size=3)
        async with store.connection():
            room = await store.get_room("demo")
            if room:
                print(await store.get_timeline(room.id))
    finally:
        await store.close()


asyncio.run(main())
```

`async with PostgresStore(url) as store` initializes the pool with its
default limits (2 to 10 connections) and closes it on exit. A
`store.connection()` block holds one connection for sequential calls.
Each write commits independently. Use `commit_event` for an atomic write.

Opening a legacy v1 schema raises `PostgresSchemaError`. Inspect it with
`await store.migrate()` on the same store. Back up the database before
any destructive migration. Replacing the v1 tables requires both
`dry_run=False` and `confirm=True`.

### Room locks and full-text search

Use `PostgresAdvisoryLockManager` with an SDK that exports
`roomkit.track_host_room_lock`. It uses the same lock keys as the Python
SDK, so both drivers serialize writes to the same room during migration.
Pass the initialized manager to `RoomKit(lock_manager=locks, store=store)`.
The manager needs its own pool so a held lock never takes the last
connection available to a query. Size its pool for the number of rooms
that can be active at once.

`PostgresKnowledgeSource` ranks documents with PostgreSQL full-text search.
Choose a text search configuration installed on your server. Use a unique
document ID across rooms. Reusing an ID updates the original document.
Pass `room_id` to search only that room. Omitting it searches every room.

```python
import asyncio
import os

from roomkit_providers.knowledge import PostgresKnowledgeSource
from roomkit_providers.store import PostgresAdvisoryLockManager


async def main() -> None:
    url = os.environ["DATABASE_URL"]
    locks = PostgresAdvisoryLockManager(url, max_size=2)
    source = PostgresKnowledgeSource(url, source_name="support", language="english")
    try:
        await locks.init()
        await source.init(min_size=1, max_size=3)
        async with locks.locked("demo"):
            await source.index(
                "Refunds take five days.", {"id": "demo-refunds", "room_id": "demo"}
            )
            for hit in await source.search("refund", room_id="demo"):
                print(hit.content, hit.score)
    finally:
        await source.close()
        await locks.close()


asyncio.run(main())
```

### Moving from asyncpg

Each native provider accepts a URL or `PG*` settings and rejects a
non-null `pool=`. If your application supplies an asyncpg pool, keep
the corresponding SDK import until you can budget for a separate pool.
For example, two pools capped at ten connections each can together use
twenty connections per process.

| Existing import | Native import |
| --- | --- |
| `roomkit.store.PostgresStore` | `roomkit_providers.store.PostgresStore` |
| `roomkit.store.PostgresAdvisoryLockManager` | `roomkit_providers.store.PostgresAdvisoryLockManager` |
| `roomkit.knowledge.PostgresKnowledgeSource` | `roomkit_providers.knowledge.PostgresKnowledgeSource` |

## Redis infrastructure

The native backends open their own connections. Install the Python wheel
and pass a Redis URL to each backend. The default is
`redis://localhost:6379`. Redis Streams delivery needs Redis 6.2 or later.

| SDK import | Native import |
| --- | --- |
| `roomkit.RedisTurnBackend` | `roomkit_providers.turns.RedisTurnBackend` |
| `roomkit.delivery.RedisDeliveryBackend` | `roomkit_providers.delivery.RedisDeliveryBackend` |
| `roomkit.orchestration.RedisStatusBackend` | `roomkit_providers.orchestration.RedisStatusBackend` |
| `roomkit.realtime.RedisRealtimeBackend` | `roomkit_providers.realtime.RedisRealtimeBackend` |

```python
import os

from roomkit import RoomKit
from roomkit.orchestration import StatusBus
from roomkit_providers.delivery import RedisDeliveryBackend
from roomkit_providers.orchestration import RedisStatusBackend
from roomkit_providers.realtime import RedisRealtimeBackend

url = os.environ["REDIS_URL"]
kit = RoomKit(
    delivery_backend=RedisDeliveryBackend(url),
    status_bus=StatusBus(backend=RedisStatusBackend(url)),
    realtime=RedisRealtimeBackend(url),
)
```

Use the kit as an async context manager to stop workers and subscriptions.
For distributed turns, pass `RedisTurnBackend(url)` as `turn_backend` and
configure the same URL, namespace and timeouts on the executors.
Processes sharing a namespace can publish work for each other. Restrict
access to trusted peers.

For an application that shares a `redis.asyncio` client, keep the SDK
import and its Redis extra until you can give the backend its own
connections. The new imports reject a non-null `client=` and identify
the corresponding SDK import. The URL path needs no Python Redis driver.
Keep your existing prefixes and consumer group during migration. Delivery
is at least once. Live status and realtime subscriptions can miss updates
during a disconnect. The shared status history remains available via
`recent()`.

## Tracing and profiling

For Python, change the import from `roomkit.telemetry` to
`roomkit_providers.telemetry` for `OpenTelemetryProvider` and
`PyroscopeProfiler`. Keep the core telemetry types in `roomkit.telemetry`.
Install the [optional Python integrations](guide/python.md#tracing-and-profiling)
you use. Existing exporters and collectors stay in the application.

Rust applications can use [OpenTelemetry](crates/roomkit-providers-opentelemetry)
for traces and metrics and [Pyroscope](crates/roomkit-providers-pyroscope)
for CPU profiles with room, session, backend and channel labels.

## Decision classifiers

A classifier answers a batch of named questions about the same state. Use
`answers.yes(name)` for a probability, `answers.choice(name)` for the selected
option or `answers.score(name)` for the expected level (starting at zero).
The choice and score answers also carry their probabilities.

The [Python package](guide/python.md#installation) includes these classifiers.

| `CLASSIFIER` in the examples | Rust type | Python module under `roomkit_providers.classifiers` | Default model and settings |
| --- | --- | --- | --- |
| `jev` | `JevClassifier` | `jev.JevClassifier` | `jev-latest` or `TYPESAFE_DEFAULT_MODEL`, with `TYPESAFE_API_KEY` |
| `gemini` | `GeminiClassifier` | `gemini.GeminiClassifier` | [`gemini-decision-2`](https://aistudio.google.com/docs/decisions-api), with `GEMINI_API_KEY` |
| `openai` | `OpenAiClassifier` | `openai.OpenAIClassifier` | [`gpt-6-luna`](https://developers.openai.com/api/docs/guides/decisions), with `OPENAI_API_KEY` |
| `llamacpp` | `LlamaCppClassifier` | `llamacpp.LlamaCppClassifier` | Managed `LiquidAI/d1-2B-GGUF:Q8_0` or a running server with `CLASSIFIER_BASE_URL` **including** `/v1` and `CLASSIFIER_MODEL` |
| `mlx` | `MlxClassifier` | `mlx.MLXClassifier` | [Nemotron 3.5 Decision on Apple silicon](crates/roomkit-providers-mlx/README.md) with a local snapshot in `CLASSIFIER_MODEL` and an absolute interpreter path in `CLASSIFIER_PYTHON` |
| `system_one` | `SystemOneClassifier` | `system_one.SystemOneClassifier` | Set the server root in `CLASSIFIER_BASE_URL` **without** `/v1` and the served model in `CLASSIFIER_MODEL` |
| `nemotron` | `SystemOneClassifier` | `system_one.SystemOneClassifier` | [NVIDIA Nemotron 3.5 Decision 8B BF16](https://huggingface.co/nvidia/NVIDIA-Nemotron-3.5-Decision-8B-BF16) on a compatible System One server |

Both `voice_channel` and `voice_local_agent` read these variables. The default
is `off` for a fixed reply model and `jev` when routing between models.
`CLASSIFIER_MODEL` overrides any default. The selected classifier receives
the conversation even when the reply model runs locally.

To run Nemotron locally on Apple silicon, follow the [MLX setup](crates/roomkit-providers-mlx/README.md#setup).
The worker keeps the weights loaded between batches and runs offline.

For an existing Nemotron server on port 8000, set the following before
running either example. The client posts to `/v1/systemone`. Use
`CLASSIFIER_MODEL` if the server uses an alias. Both `system_one` and
`nemotron` accept an optional `CLASSIFIER_API_KEY` and allow plain HTTP
only on loopback. The server hosts the weights.

```sh
export CLASSIFIER=nemotron
export CLASSIFIER_BASE_URL=http://127.0.0.1:8000
```

In Python, use RoomKit's own questions and answers. The native providers
require no vendor SDK. Supply the API key explicitly for Gemini and OpenAI.
Passing a Python SDK client explicitly with `client=`
uses the adapter in this package and leaves the client open.

```python
import os
from roomkit import ChoiceQuestion, YesNoQuestion
from roomkit_providers.classifiers.gemini import GeminiClassifier

async def decide(text: str):
    async with GeminiClassifier(os.environ["GEMINI_API_KEY"]) as classifier:
        answers = await classifier.classify(text, {
            "done": YesNoQuestion("Has the caller finished speaking?"),
            "route": ChoiceQuestion("Which team?", {"sales": "Orders", "help": "Support"}),
        })
        return answers.yes("done"), answers.choice("route")
```

For Rust, import the classifier from its provider crate and the trait from
`roomkit_ai`. Pass the API key directly to the Gemini or OpenAI constructor.

```rust
use roomkit_ai::classifiers::{Classifier, Question, Questions, SharedState, YesNoQuestion};
use roomkit_providers_openai::OpenAiClassifier;

async fn finished(key: &str, text: &str) -> Result<f64, roomkit::ChannelError> {
    let classifier = OpenAiClassifier::new(Some(key), Default::default())?;
    let questions = Questions::new();
    questions.insert("done", Question::YesNo(YesNoQuestion::new("Is the turn complete?")));
    let state = SharedState::new(serde_json::json!(text));
    let answers = classifier.classify(&state, &questions).await?;
    classifier.close().await?;
    answers.yes("done")
}
```

For Gemini and OpenAI, `classify` sends structured state as JSON text.
Use `classify_content` on a native client for Gemini content blocks or
OpenAI input messages with media. For a model that supports JSON schemas,
`roomkit_providers_client::decisions::LlmClassifier` gives discrete answers.
For scripted tests, use `roomkit_ai::classifiers::MockClassifier`. Python
exposes RoomKit's `LLMClassifier` and `MockClassifier` directly from
`roomkit_providers.classifiers`.

### Test a classifier

Run the [decision example](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/models/decisions.rs) from the repository
root. By default it uses a scripted System One server on loopback, even
when API keys are set. It needs no microphone, reply model or GPU.

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example decisions
```

To test a model, configure the selected provider as listed above and
add `--live`. This sends two sample messages, each with three questions.
Hosted requests may incur charges.

```sh
# After the MLX setup above, both sample messages stay on the Mac.
CLASSIFIER=mlx cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example decisions -- --live

CLASSIFIER=gemini cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example decisions -- --live
CLASSIFIER=nemotron CLASSIFIER_BASE_URL=http://127.0.0.1:8000 \
  cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example decisions -- --live
```

To try Nemotron without a GPU, get a preview-enabled key from
[NVIDIA Build](https://build.nvidia.com/nvidia/nemotron-3.5-decision-8b)
and set `NVIDIA_API_KEY` in your shell. The [hosted API](https://build.nvidia.com/nvidia/nemotron-3.5-decision-8b/apireference)
expects text in `state` and uses its own model ID. The example sends only
the two fixed sample messages and their questions.

```sh
CLASSIFIER=nemotron \
CLASSIFIER_BASE_URL=https://integrate.api.nvidia.com \
CLASSIFIER_MODEL=nvidia/nemotron-3.5-decision-8b \
CLASSIFIER_API_KEY="${NVIDIA_API_KEY:?Set NVIDIA_API_KEY first}" \
  cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example decisions -- --live
```

The first message asks for an urgent cancellation. Expect `cancel`, a
cancellation probability above 0.5 and an urgency score above 1 out of 2.
The second asks to reschedule without urgency. Expect `move` and values
below both thresholds. The example prints each batch and elapsed time.
A failed check or request returns a nonzero exit code. These two cases
check basic behavior. Use representative conversations to assess accuracy.

## Layout

| Path | Contents |
| --- | --- |
| `crates/roomkit-providers-http` | Outbound URL validation (`validate_public_url`, and `validate_api_base_url` for the base URL a key rides to), and the HTTP support the providers share: bounded readers of server-sent events and of JSON lines, and the TLS configuration of their clients, which trusts the certificate authorities the environment or the system names |
| `crates/roomkit-providers-client` | The HTTP client a provider is built on, written once for every provider: a request and its tries, the proxies it reads from the environment, the bounds of an answer and of a stream, the base URLs refused when a provider is built, the one exit of failures, and, for a provider's tests, the replay of its recorded wire cases against a local fake |
| `crates/roomkit-providers-openai` | The OpenAI provider (`OpenAi`): whole answers, streams and the model listing, its configuration (`OpenAiConfig`), the wire cases it replays, and two examples, against a local server and behind a local proxy; and the providers of fourteen vendors on the same wire, `DeepSeek`, `Kimi`, `MiniMax`, `Xai`, `Cerebras`, `Qwen`, `Meta`, `MuseInference`, `OpenRouter`, `LiteLlm`, `Vercel`, `Bedrock`, `AzureAi` and `Vllm`, each with its configuration |
| `crates/roomkit-providers-anthropic` | The Anthropic provider (`Anthropic`): whole answers, streams and the model listing on the Messages API, its configuration (`AnthropicConfig`), the wire cases it replays, and an example against a local server |
| `crates/roomkit-providers-gemini` | The Gemini provider (`Gemini`): whole answers, streams and the model listing on Google's Developer API, its configuration (`GeminiConfig`), and the wire cases it replays; Gemini on Vertex AI (`GeminiVertex`, `GeminiVertexConfig`), as a service account, and its own wire cases |
| `crates/roomkit-providers-mistral` | The Mistral provider (`Mistral`): whole answers, streams and the model listing on Mistral's chat completions, its configuration (`MistralConfig`), and the wire cases it replays |
| `crates/roomkit-providers-ollama` | The Ollama provider (`Ollama`): whole answers, streams of JSON lines and the listing of the models a server holds, on Ollama's native API, its configuration (`OllamaConfig`), and the wire cases it replays |
| `crates/roomkit-providers-polargrid` | The PolarGrid provider (`PolarGrid`): whole answers, streams and the model listing on the chat completions of an edge, pinned or picked by the autorouter, its configuration (`PolarGridConfig`), and the wire cases it replays |
| [`crates/roomkit-providers-system-one`](crates/roomkit-providers-system-one/README.md) | System One protocol and classifier for hosted and self-hosted decision models, including NVIDIA Nemotron 3.5 Decision |
| [`crates/roomkit-providers-mlx`](crates/roomkit-providers-mlx/README.md) | Local Nemotron 3.5 Decision 8B BF16 on Apple silicon in Rust and Python |
| [`crates/roomkit-providers-jev`](crates/roomkit-providers-jev/README.md) | TypeSafe Jev decision model for typed RoomKit classification |
| [`crates/roomkit-providers-nemotron`](crates/roomkit-providers-nemotron/README.md) | Local Nemotron 3 streaming speaker activity and Parakeet per-speaker STT on CPU |
| [`crates/roomkit-providers-livekit`](crates/roomkit-providers-livekit/README.md) | LiveKit conference rooms, participant access, moderation, subscriptions and interruptible bot audio. |
| [`crates/roomkit-providers-bedrock`](crates/roomkit-providers-bedrock/README.md) | Amazon Nova 2.5 Sonic speech-to-speech conversations on Bedrock Runtime |
| [`crates/roomkit-providers-meta`](crates/roomkit-providers-meta/README.md) | Hosted and local Muse chat, image editing, video jobs, media understanding, SAM 3.1, speaker diarization and realtime voice |
| [`crates/roomkit-providers-deepgram`](crates/roomkit-providers-deepgram/README.md) | Voice Agent (`DeepgramAgentProvider`) and speech recognition (`DeepgramSttProvider`) for recordings and live microphone input |
| [`crates/roomkit-providers-qwen`](crates/roomkit-providers-qwen/README.md) | Qwen Audio 4 recognition of live speech and recordings, streaming synthesis and voice cloning on QwenCloud |
| [`crates/roomkit-providers-inworld`](crates/roomkit-providers-inworld/README.md) | Inworld STT 1.5 for recorded clips and continuous streams |
| [`crates/roomkit-providers-soniox`](crates/roomkit-providers-soniox/README.md) | Omnio interactions with speech, typed messages, application state and functions |
| [`crates/roomkit-providers-elevenlabs`](crates/roomkit-providers-elevenlabs/README.md) | ElevenLabs Agents (`ElevenLabsRealtimeProvider`) and speech synthesis (`ElevenLabsTtsProvider`) for complete audio clips and streamed playback |
| [`crates/roomkit-providers-transcribe-cpp`](crates/roomkit-providers-transcribe-cpp/README.md) | Embedded Cohere Transcribe 2 and Nano GGUF recognition with CPU, Metal or Vulkan in Rust and Python |
| [`crates/roomkit-providers-tinyasr`](crates/roomkit-providers-tinyasr/README.md) | TinyASR wake phrases and speech recognition on CPU, on weights that allow commercial use, in Rust and Python |
| [`crates/roomkit-providers-duplex-cpp`](crates/roomkit-providers-duplex-cpp/README.md) | Local DuplexKit engine with a Rust session shared by Python |
| [`crates/roomkit-providers-mlx-audio`](crates/roomkit-providers-mlx-audio/README.md) | Local Cohere Transcribe 2 and Nano speech recognition with MLX Audio on Apple silicon, in Rust and Python |
| [`crates/roomkit-providers-zonos`](crates/roomkit-providers-zonos/README.md) | ZONOS3 Mini voice discovery and streaming 44.1 kHz speech in Rust and Python |
| [`crates/roomkit-providers-neutts`](crates/roomkit-providers-neutts/README.md) | Local NeuTTS Mini speech synthesis in nine languages with 24 kHz audio in Rust and Python |
| [`crates/roomkit-providers-phonon`](crates/roomkit-providers-phonon/README.md) | Local Phonon speech synthesis with automatic sentence delivery and 24 kHz audio in Rust and Python |
| [`crates/roomkit-providers-gradium`](crates/roomkit-providers-gradium/README.md) | Gradium streaming recognition with semantic VAD, interruptible synthesis and two- or three-speaker dialogue |
| [`crates/roomkit-providers-local-models`](crates/roomkit-providers-local-models/README.md) | Find and download the local models the speech providers run, from a program or a terminal (`roomkit-local-models`), in the directory RoomKit's Python uses |
| [`crates/roomkit-providers-nearfield`](crates/roomkit-providers-nearfield/README.md) | Local isolation of the voice nearest to the microphone with Nearfield, without a voice sample |
| [`crates/roomkit-providers-sherpa-onnx`](crates/roomkit-providers-sherpa-onnx/README.md) | Local streaming and offline STT with sherpa-onnx and 16 kHz DPDFNet2 noise suppression or VoxLock speaker isolation |
| `crates/roomkit-providers-sendgrid` | The SendGrid email provider (`SendGrid`): a room's message sent through the v3 Mail Send API, its configuration (`SendGridConfig`), and the wire cases it replays |
| `crates/roomkit-providers-elasticemail` | The Elastic Email provider (`ElasticEmail`): a room's message sent as the form of the v2 API, its configuration (`ElasticEmailConfig`), and the wire cases it replays |
| `crates/roomkit-providers-messenger` | The Facebook Messenger provider (`FacebookMessenger`): a room's message sent through the Send API, its webhook's signature checked, its webhook read (`parse_messenger_webhook`), its configuration, and the cases captured on RoomKit's Python provider that it replays: what it sends and gives, what its signature check decides, and what its webhook reader makes of a payload |
| `crates/roomkit-providers-webhook` | For WhatsApp through Twilio, use `TwilioWhatsApp` and
`parse_twilio_whatsapp_webhook` from `roomkit_providers.whatsapp.twilio`
in Python or the Twilio crate in Rust. Reuse the SMS `TwilioConfig`.

The generic HTTP webhook provider (`WebhookHttp`): a room's message posted as JSON to a configured URL, signed with HMAC-SHA256, the body and headers shaped by a `WebhookShape` (RoomKit's envelope by default); the reader of a caller's JSON (`parse_http_webhook`), its configuration, and the cases captured on RoomKit's Python provider that it replays: what it sends and gives, and what its reader makes of a payload |
| `crates/roomkit-providers-telegram` | The Telegram Bot API provider (`TelegramBot`, `TelegramBotApi`): a room's message rendered from Markdown as telegramify-markdown renders it (ported on pulldown-cmark, its MIT notice in `LICENSE-telegramify-markdown`) and sent through the Bot API, the Bot API's other methods, its webhook's secret token checked, its webhook read (`parse_telegram_webhook` and the other readers), held to cases captured on RoomKit's Python provider and on telegramify-markdown. |
| `crates/roomkit-providers-teams` | The Microsoft Teams provider (`BotFrameworkTeams`): its configuration (`TeamsConfig`), a Bot Framework request's token checked as botbuilder's adapter checks it, against the keys Microsoft publishes, the conversations it can send to kept (`ConversationReferenceStore`), a room's message sent to one through the connector with the bot's token (roomkit-auth's `MicrosoftEntra`), a conversation started, an activity's roster read, and an activity read (`parse_teams_webhook` and the other readers), held to cases captured on RoomKit's Python provider. |
| `crates/roomkit-providers-discord` | The Discord bot provider and gateway (`DiscordBot`, `DiscordGateway`): the bot's connection to Discord's gateway on twilight-gateway, each message read as RoomKit's `parse_discord_message` reads it and each reaction but the bot's own handed on, the guilds' channels kept; a room's message sent to a channel over Discord's REST API with discord.py's rate limits and tries, and the bot's reactions; held to cases captured on RoomKit's Python provider and source. |
| `crates/roomkit-providers-buzz` | The Buzz provider and relay source (`Buzz`, `BuzzRelay`): the agent's connection to a Buzz relay (Nostr, NIP-42), its join, presence and owner's commands, each message read as RoomKit's `parse_buzz_event` reads it and each reaction handed on, every event checked before it is read; a room's message, a reaction and its retraction posted through the relay's HTTP bridge (NIP-98); the events built and signed by Block's `buzz-sdk`; held to cases captured on RoomKit's Python provider and source. |
| `crates/roomkit-providers-twilio`, `crates/roomkit-providers-sinch`, `crates/roomkit-providers-telnyx`, `crates/roomkit-providers-voicemeup` | The SMS providers of Twilio (`TwilioSms`), Sinch (`SinchSms`), Telnyx (`TelnyxSms`) and VoiceMeUp (`VoiceMeUpSms`): a room's message sent through the vendor's API, its webhook's signature checked, its webhook read (`parse_<vendor>_webhook`, VoiceMeUp's `parse_inbound`, which joins a split MMS, and `extract_<vendor>_meta`), their configurations, and the cases captured on RoomKit's Python provider that each replays: what it sends and gives, what its signature check decides, and what its webhook readers make of a payload. The Twilio and Telnyx crates also hold their RCS providers (`TwilioRcs`, `TelnyxRcs`, Telnyx's with `check_capability`), their webhook's readers (`parse_<vendor>_rcs_webhook`) and the RCS cases each replays |
| `crates/roomkit-providers-redis` | Distributed turns, delivery queues, status history and realtime events in Rust and Python. Test against a local server with `make redis-test` |
| `bindings/python` | The native extension of the Python package (PyO3), a workspace of its own: the Rust workspace builds without a Python interpreter. One class holds any provider of the contract, and the entries Python calls are written once for every vendor (`src/vendor.rs`); `src/vendors` holds each provider's own part, its configuration and how it is built; an image provider is held and crossed by `src/image.rs`, its entries written once in `src/image_vendor.rs`; an email provider by `src/email.rs`, its entries in `src/email_vendor.rs` |
| `bindings/python-forms` | The JSON forms of RoomKit's Python models, read into and written from the types of RoomKit's Rust core: what crosses to Python, and what a recorded case holds. The conversion and nothing else |
| `python/roomkit_providers` | The Python package, by kind then by vendor: `roomkit_providers.llm` holds what every provider of a language model shares, a RoomKit `AIProvider` over a provider of the contract and what every configuration does, `roomkit_providers.llm.openai` holds `OpenAI` and `OpenAIConfig`, `roomkit_providers.llm.anthropic` holds `Anthropic` and `AnthropicConfig`, `roomkit_providers.llm.gemini` holds `Gemini` and `GeminiConfig`, `roomkit_providers.llm.mistral` holds `Mistral` and `MistralConfig`, `roomkit_providers.llm.ollama` holds `Ollama` and `OllamaConfig`, `roomkit_providers.llm.polargrid` holds `PolarGrid` and `PolarGridConfig`, `roomkit_providers.llm.vertex` holds `GeminiVertex` and `GeminiVertexConfig`, `roomkit_providers.llm.deepseek`, `.kimi`, `.minimax`, `.xai`, `.cerebras`, `.qwen`, `.meta`, `.muse_inference`, `.openrouter`, `.litellm`, `.vercel`, `.bedrock`, `.azure` and `.vllm` hold `DeepSeek`, `Kimi`, `MiniMax`, `XAI`, `Cerebras`, `Qwen`, `Meta`, `MuseInference`, `OpenRouter`, `LiteLLM`, `AzureAI`, `VLLM` and their configurations, a class statement each; `roomkit_providers.image` holds what every image provider shares, a RoomKit `ImageProvider` over an image provider of the contract, and `roomkit_providers.image.openai` and `.gemini` hold `OpenAIImage`, `GeminiImage` and their configurations; `roomkit_providers.email` holds what every email provider shares, a RoomKit `EmailProvider` over an email provider of the contract, and `roomkit_providers.email.sendgrid` and `.elasticemail` hold `SendGrid`, `ElasticEmail` and their configurations; `roomkit_providers.sms` holds what every SMS provider shares, a RoomKit `SMSProvider` over an SMS provider of the contract, the makers of a webhook's readers and `extract_sms_meta`, and `roomkit_providers.sms.twilio`, `.sinch`, `.telnyx` and `.voicemeup` hold `TwilioSMS`, `SinchSMS`, `TelnyxSMS`, `VoiceMeUpSMS`, their configurations and their webhook's readers; `roomkit_providers.rcs` holds what every RCS provider shares, a RoomKit `RCSProvider` over an RCS provider of the contract and the maker of a webhook's reader, and `roomkit_providers.rcs.twilio` and `.telnyx` hold `TwilioRCS`, `TelnyxRCS`, their configurations and their webhook's readers; `roomkit_providers.messenger` holds what every Messenger provider shares, a RoomKit `MessengerProvider` over a Messenger provider of the contract and the maker of a webhook's reader, and `roomkit_providers.messenger.facebook` holds `FacebookMessenger`, `MessengerConfig` and `parse_messenger_webhook`; `roomkit_providers.telegram` holds what every Telegram provider shares, a RoomKit `TelegramProvider` over a Telegram provider of the contract with the platform's API, the API alone (`Api`), the makers of its readers and their dataclasses, and `roomkit_providers.telegram.botapi` holds `TelegramBot`, `TelegramBotAPI`, `TelegramConfig` and the readers; `roomkit_providers.teams.botframework` holds `BotFrameworkTeams`, `TeamsConfig` and the readers of an activity; `roomkit_providers.http` holds what every HTTP webhook provider shares, a RoomKit `HTTPProvider` over an HTTP provider of the contract that builds what it posts as RoomKit's does (`build_payload`, `build_headers`) and the maker of a webhook's reader, and `roomkit_providers.http.webhook` holds `WebhookHTTP`, `HTTPProviderConfig` and `parse_http_webhook` |
| `tests/python` | The Python tests: what every provider shares, against a scripted provider of no vendor; the criterion that adding a provider changes none of it; the replay of each provider's recorded wire cases through its class; a RoomKit agent over each; cancellation, event loops and threads, the interpreter's exit; and the snapshot of the public API |
| [`local_server.py`](https://github.com/roomkit-live/roomkit-examples/blob/main/python/models/providers/local_server.py) | A Python program that asks a stand-in server on a local port, whole and streamed |
| [`roomkit_agent.py`](https://github.com/roomkit-live/roomkit-examples/blob/main/python/agents/providers/roomkit_agent.py) | A RoomKit agent over the provider: it answers a message, calls a tool and streams its answer, against a stand-in server on a local port |
| [`anthropic_agent.py`](https://github.com/roomkit-live/roomkit-examples/blob/main/python/agents/providers/anthropic_agent.py) | The same agent over `Anthropic`: the model reasons, calls a tool, and the round goes back with its signed reasoning |
| [Rust examples](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/README.md) | 38 programs covering agents, model servers, voice, video and storage. The shared helpers include local test servers and a WebSocket channel. |
| `benchmarks/crossing.py` | What a turn costs through a provider of the package (`--provider openai` or `anthropic`), and through RoomKit's own Python provider where its SDK is installed |
| `benchmarks/footprint.py`, `benchmarks/fork_children.py` | The threads and the connections a busy provider holds, and how often a child forked under load hangs |
| `guide/python.md` | The Python guide |
| `scripts/check-python.py` | Builds a wheel and a source distribution, installs each beside RoomKit and runs the Python tests and the examples on it (`scripts/artifact_files.py` holds what a distribution may contain, `scripts/native-notices.py` the notices of the extension's dependencies, `scripts/api-snapshot.py` rewrites the API snapshot, `scripts/roomkit_env.py` names the RoomKit of the environment) |
| `scripts/no-network.sh` | Runs a command where no network is reachable but loopback, without the proxy and certificate variables of the machine: the tests, the examples and the benches go through it. Where the machine lets a user make no such place, it runs nothing and fails, unless `ROOMKIT_PROVIDERS_ALLOW_NETWORK=1` is set (`scripts/no-network-test.sh` checks it) |
| `scripts/generate_python_forms.py` | Writes what RoomKit's Python gives, which the contract's tests compare with: the JSON forms of its models and the decisions of its call rules |
| `scripts/generate_python_public_urls.py` | Writes what RoomKit's Python `validate_public_url` decides of a table of URLs, which the HTTP crate's tests replay |
| `scripts/generate_python_api_base_urls.py` | Writes what RoomKit's Python `validate_api_base_url` decides of a table of base URLs, which the HTTP crate's tests replay |
| `scripts/generate_sendgrid_email_cases.py`, `scripts/generate_elasticemail_email_cases.py` | Run RoomKit's Python SendGrid and Elastic Email providers against a fake endpoint and write what each sends, gives and measures, case by case (`scripts/sendgrid_email_cases.py` and `scripts/elasticemail_email_cases.py` hold the cases) |
| `scripts/generate_twilio_sms_cases.py`, `scripts/generate_sinch_sms_cases.py`, `scripts/generate_telnyx_sms_cases.py`, `scripts/generate_voicemeup_sms_cases.py` | Run RoomKit's Python Twilio, Sinch, Telnyx and VoiceMeUp SMS providers and write three fixtures each: what each sends, gives and measures against a fake endpoint, what its signature check decides, and what its webhook parser and the readers of `WebhookMeta` make of a payload (`scripts/<vendor>_sms_cases.py`, `<vendor>_sms_signature_cases.py` and `<vendor>_sms_inbound_cases.py` hold the cases, `scripts/sms_capture.py` what the four share) |
| `scripts/generate_messenger_cases.py` | Runs RoomKit's Python Facebook Messenger provider and writes three fixtures: what it sends, gives and measures against a fake of the Send API, what its signature check decides, and what `parse_messenger_webhook` makes of a payload (`scripts/messenger_cases.py`, `messenger_signature_cases.py` and `messenger_inbound_cases.py` hold the cases) |
| `scripts/generate_webhook_cases.py` | Runs RoomKit's Python webhook provider and writes two fixtures: what it sends, gives and measures against a fake of the webhook, its URL's name resolved from a table it carries, and what `parse_http_webhook` makes of a payload (`scripts/webhook_cases.py` and `webhook_inbound_cases.py` hold the cases) |
| `scripts/generate_telegram_cases.py` | Runs RoomKit's Python Telegram provider and writes four fixtures: what each call (a send, a Bot API method) sends, gives and measures against a fake of the Bot API, what its secret-token check decides, what its webhook reader and its other readers make of a payload. `scripts/generate_telegram_render_cases.py` writes what telegramify-markdown makes of a corpus of Markdown texts (`telegram_render_cases.py`); `scripts/generate_telegram_tables.py` writes the LaTeX, media type and case-folding tables the crate ports from Python. |
| `scripts/generate_teams_cases.py` | Runs RoomKit's Python Microsoft Teams provider and writes four fixtures: what its configuration keeps or refuses (`teams_config_cases.py`), what `verify_signature` decides of a request and which of Microsoft's documents it fetches, served by the case at its instant (`teams_signature_cases.py`), what its readers make of an activity (`teams_inbound_cases.py`), and what each call that reaches Microsoft (a send, a conversation created, the roster read, a conversation kept) asks Entra and the connector, waits and gives, against a fake put where urllib3 makes a request (`teams_send_cases.py`). |
| `scripts/generate_twilio_rcs_cases.py`, `scripts/generate_telnyx_rcs_cases.py` | Run RoomKit's Python Twilio and Telnyx RCS providers and write three fixtures each: what each sends, gives and measures against a fake endpoint (and what Telnyx's `check_capability` asks and answers), what its signature check decides, on the SMS providers' signature cases, and what its webhook parser makes of a payload (`scripts/<vendor>_rcs_cases.py` and `<vendor>_rcs_inbound_cases.py` hold the cases, `scripts/rcs_capture.py` what the two share) |
| `scripts/generate_python_proxy_cases.py` | Writes which proxy the client of RoomKit's Python providers takes for a table of environments, which the client crate's tests replay |
| `scripts/generate_openai_config_forms.py` | Writes the JSON forms of RoomKit's Python `OpenAIConfig`, which the OpenAI crate's tests compare with |
| `scripts/generate_openai_chat_cases.py` | Runs RoomKit's Python OpenAI provider against a fake endpoint and writes what it sends and reads, case by case (`scripts/openai_chat_cases.py` holds the cases) |
| `scripts/generate_anthropic_config_forms.py` | Writes the JSON forms of RoomKit's Python `AnthropicConfig`, which the Anthropic crate's tests compare with |
| `scripts/generate_anthropic_messages_cases.py` | Runs RoomKit's Python Anthropic provider against a fake endpoint and writes what it sends and reads, case by case (`scripts/anthropic_messages_cases.py` holds the cases) |
| `scripts/wire_capture.py` | What the scripts that capture a provider's wire cases share: what a case is, how the fake answers, how an exchange, an outcome and a failure are written, and the send of an email, an SMS, an RCS or a Messenger provider, and an RCS provider's check of a number |
| `scripts/generate_printable_ranges.py` | Writes the table of the characters Python's `repr` writes as they are |
| `scripts/generate_outside_text_tables.py` | Writes the tables the contract reads a text from outside with: what each character reads as in a tag, the classes of characters, and canonical composition |
| `scripts/generate_python_outside_text.py` | Writes what RoomKit's Python `fence` and `identifier` make of a table of texts and names, which the contract's tests compare with |
| `scripts/unicode_notice.py` | The notice of the Unicode License V3, which the scripts that read Python's Unicode data write as their crate's `LICENSE-UNICODE` |

## Try a local interruptible voice conversation

The experimental [French voice agent](poc/duplex-kv/README.md) combines Cohere Transcribe 2,
a local GGUF model through duplex.cpp, and Phonon. It keeps listening while
speaking and trims an interrupted answer to the last confirmed word. The provider uses
`DuplexTurn` and `DuplexPlayback` from the SDK when available. A compatibility
module supports older SDKs back to RoomKit 0.123. The guide describes the macOS setup, the optional word aligner, and the two
replays that run without opening real audio devices.

## Try a Fish Audio Realtime voice conversation

Set `FISH_API_KEY` on the server and run the browser example with `realtime-1-mini`.

```sh
FISH_LANGUAGE=fr-CA cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example gpt_live -- --serve-fish
```

Open <http://127.0.0.1:8788/>, wear headphones and select **Start conversation**.
Select **Hang up** to end the billable session. The [Fish Audio guide](crates/roomkit-providers-fish-audio/README.md)
covers voice selection, interruptions and headset examples with RoomKit tools in Rust and Python.

## Try Muse Realtime Voice

Set `META_API_KEY` in the server environment, then run the following command
and open <http://127.0.0.1:8787/>. Select **Hang up** to stop billing.

```sh
META_REALTIME_VOICE=cedar cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example gpt_live -- --serve-meta
```

The [Meta guide](crates/roomkit-providers-meta/README.md#muse-realtime-voice)
covers 24 kHz audio and turn detection. The [Python example](https://github.com/roomkit-live/roomkit-examples/blob/main/python/realtime/providers/meta_realtime.py)
demonstrates both RoomKit and hosted reasoning with an application tool.

## Try a Gemini Live or GPT-Live voice conversation

With `GEMINI_API_KEY` set in the server environment, start a Gemini 4 Live call from the repository root.

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example gpt_live -- --serve-gemini
```

Open <http://127.0.0.1:8787/>, click **Start conversation** and allow microphone access. Speak into the microphone to hear Gemini’s response and see both sides of the transcript. The server defaults to `gemini-4-live` and keeps the API key on the server. To try **Gemini Live 1**, run the same command with `GEMINI_LIVE_MODEL=gemini-live-1`. Rust applications can use `GeminiLiveProvider` from the Gemini crate with the `live` feature. [Gemini crate guide](crates/roomkit-providers-gemini/README.md#gemini-live-voice)

To try [Gemini Live Duplex 1](crates/roomkit-providers-gemini/README.md#gemini-live-duplex-1), restart the server with the following command.

```sh
GEMINI_LIVE_MODEL=gemini-live-duplex-1 cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example gpt_live -- --serve-gemini
```

Reload the page and use a headset. Try asking a follow-up while the assistant is still speaking. Duplex is optimized for English. Click **Hang up** when you finish. The microphone stays open and [Google counts silence as session time](https://aistudio.google.com/docs/live-api/duplex#websocket-keepalive).

### GPT-Live in the browser

With `OPENAI_API_KEY` set in the server environment, run this command from the repository root.

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example gpt_live -- --serve
```

Open <http://127.0.0.1:8787/> with a headset, click **Start conversation** and allow microphone access. Ask a question, listen to the response, then ask a follow-up in the same call. **Hang up** releases the microphone and ends the session. The Rust server uses `gpt-live-1.1` with hosted reasoning on `gpt-5.6-terra`. Set `OPENAI_LIVE_MODEL` or `OPENAI_REASONING_MODEL` to select models available to your account. The API key stays on the server.

To try GPT-Live 1.2 audio, set `OPENAI_LIVE_MODEL=gpt-live-1.2` before
starting the server. For direct browser-to-model video, see
[GPT-Live camera input](crates/roomkit-providers-openai/README.md#direct-gpt-live-camera-input).
See [reply timing and audio delegation](crates/roomkit-providers-openai/README.md#gpt-live-reply-timing-and-caller-audio).

Select **WebRTC** to send microphone audio and hear replies on a native browser audio track. The [WebRTC provider guide](crates/roomkit-providers-webrtc/README.md) covers room binding, signaling and TURN. **WebSocket** remains the default.

Use `--serve-mock` to hear a local microphone echo without credentials. Running the example with no arguments checks two audio exchanges and hangup against a local GPT-Live stand-in.

### Terminal consoles

For Python, install `roomkit-providers[console]` and import `RoomKitConsole`
from `roomkit_providers.console`. The [terminal guide](guide/python.md#terminal-consoles)
covers the dashboard, inline prompts and the CLI channel.

[Console](crates/roomkit-providers-console/README.md) provides a pinned
CLI prompt with streamed replies, Markdown and queued input. Its voice
dashboard follows one room's speech activity, transcripts and tool calls
without opening another microphone.

### Video overlays

[Native overlays](crates/roomkit-providers-overlay/README.md) draw text,
images, tables and room-scoped live subtitles on RGB24 frames. The local
recording example can preview and save the same subtitled frames.

### Browser video

Use `roomkit_providers.video.WebSocketVideoBackend` to exchange frames with
a browser. See [mounting the FastAPI route](guide/python.md#browser-video).

### Python video avatars

Use `roomkit_providers.video.MuseTalkAvatarProvider` with a local GPU
or `WebSocketAvatarProvider` with a remote animation server.
See the [avatar setup and wire format](guide/python.md#video-avatars).

### Python video filters and overlays

Import the OpenCV effects, overlays, MediaPipe face touch filter and
Ultralytics detector from `roomkit_providers.video`. RoomKit manages sessions
and subtitle hooks. See [filters and subtitles](guide/python.md#video-filters-and-subtitles)
for the optional dependencies and a pipeline example.

### Continuous video capture

Use `roomkit_providers.video.LocalVideoBackend` with the `local-video`
extra for a webcam or `ScreenCaptureBackend` with the `screen-capture`
extra for a monitor or region. Both deliver RGB frames to RoomKit.
See the [Python guide](guide/python.md#continuous-video-capture).

### Video codecs

[FFmpeg video stages](crates/roomkit-providers-ffmpeg/README.md) let a RoomKit
pipeline decode H.264, VP8, VP9 or AV1, resize raw video, encode outbound
frames as H.264 and record processed sessions to MP4. For a room recording,
`FfmpegMediaRecorder` combines audio, cameras and shared screens into one
file. The provider links to the host libraries and runs in process.
[Record and replay a microphone and webcam](crates/roomkit-providers-ffmpeg/README.md#record-and-replay-a-microphone-and-webcam)
to check the two tracks together, or run the same example with generated inputs.

### Local webcam

Preview frames from a RoomKit video channel with the [local video backend](crates/roomkit-providers-local-video/README.md).
The example opens camera 0 and displays the processed RGB frames. Press Escape or Ctrl+C to quit.

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features webcam --example webcam
```

Detect objects locally with [YOLO26n or RF-DETR Nano](crates/roomkit-providers-object-detection/README.md). The webcam example displays boxes and reports each new category through `OnVideoDetection`.
Add `--track` to number individual objects, including multiple objects of the same category.
To [detect and blur faces](crates/roomkit-providers-object-detection/README.md#detect-and-blur-faces), use `--detector yunet --model PATH --track --blur-faces`.

### Ask the voice agent about the webcam

Use a chat model that supports tool calls and a separate vision model. This
example uses the local speech models described below. Replace the three paths
with the chat GGUF, the vision GGUF and its matching projector.

```sh
STT_PROVIDER=sherpa-onnx STT_LANGUAGE=fr VOICE_VAD=ten TTS_PROVIDER=pocket \
LLM_PROVIDER=llamacpp LLM_MODEL=/models/assistant.gguf \
VISION_MODEL=/models/vision.gguf VISION_MMPROJ=/models/mmproj.gguf \
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features webrtc-aec,sherpa-onnx,local-video --example voice_channel -- --webcam --profile
```

Ask what the camera sees, change the scene, then ask again. The console
reports capture and inference times separately. Set `WEBCAM_DEVICE` to the
camera index (default 0). Press Ctrl+C to end the call.

`--webcam` lets the chat model call `describe_webcam` without further
confirmation. The model is instructed to use it only for explicit visual
questions. Each call uses `camera_capture` from `roomkit-tools-desktop` to
take a fresh photo. Only the local vision model receives the image. The chat
model receives a description or a capture error, even with a hosted chat
service. If another app holds the camera, release it there and ask again
during the same call.

On Linux, install FFmpeg on `PATH`. The tool captures from `/dev/videoN`
and removes its temporary image after reading it. This one-shot capture
does not require the Nokhwa stream used by the standalone `webcam` example.

Omit both vision paths to let llama.cpp load
`Qwen/Qwen3-VL-2B-Instruct-GGUF:Q4_K_M`. The first run may download model
files. Set `VISION_SERVER_BINARY` to select a compatible llama-server build.

### Keep a webcam live during a voice call

For a continuous feed, run the preceding command with `--webcam-stream`
in place of `--webcam`. The local video build needs the native camera
dependencies listed in the [webcam guide](crates/roomkit-providers-local-video/README.md).
Nokhwa opens the selected camera at startup and keeps it open until Ctrl+C.
If the camera is busy, voice remains available. Release the camera in the
other application and restart the stream.

RoomKit samples the feed every two seconds for the local vision model.
Set `VISION_INTERVAL_MS` to another positive interval in milliseconds.
If the model is still busy, the next sample is skipped. A failed analysis
clears the previous description.

The video channel runs in its own room so ordinary voice turns receive no
automatic scene notes. The assistant is instructed to call `describe_webcam`
only for visual questions. Each call reads the latest published observation
without taking another photo. The chat model, even if hosted, gets that text
and can remember it in the conversation. No video is recorded.

Show a red object, ask a general question, then ask what color the object is.
Replace it with a blue object and ask again after the next analysis.
Use `--profile` to see frame numbers, inference times and tool calls.
Set `VISION_TRACE_TEXT=1` with `--profile` to also print descriptions.
`VOICE_TRACE_TEXT` controls the voice transcript separately.

### Ask how many people are in view

Use `--webcam-people` with the [YOLO26n ONNX file](crates/roomkit-providers-object-detection/README.md)
and a chat model that can call tools. This mode runs the person detector
locally and needs no vision language model.

```sh
STT_PROVIDER=transcribe-cpp STT_MODEL=/models/transcribe.gguf STT_BACKEND=vulkan \
STT_LANGUAGE=fr VOICE_VAD=ten TTS_PROVIDER=phonon AEC=webrtc \
LLM_PROVIDER=llamacpp LLM_MODEL=/models/assistant.gguf \
VISION_PEOPLE_MODEL=/models/yolo26n.onnx \
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --release \
  --features webrtc-aec,sherpa-onnx,transcribe-vulkan,local-video \
  --example voice_channel -- --webcam-people --profile
```

Start alone and ask “How many people can you see?” Have a second person
step into view. The change appears in the profile without starting a voice
turn. Ask “Did anyone just appear?” within ten seconds. The assistant can
call `describe_webcam` for the current count and the last confirmed increase.
The tool sends no pixels, positions or track IDs to the conversation model.

The filter checks at most four frames per second. Two matching observations
establish the initial count or confirm an increase. Three confirm a decrease.
After two seconds without a confirmed observation the count is unavailable.
An increase means more people were detected in the image. The camera cannot
establish identity or prove that someone entered a room.

### Local microphone and speaker

Plug in a headset. For Gemini, export `GEMINI_API_KEY` and run the following command. Set `GEMINI_LIVE_VOICE` to choose a voice for the local headset.

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example gpt_live --features local-audio -- --local-gemini
```

For GPT-Live, export `OPENAI_API_KEY` in the same shell. On Debian or Ubuntu, the native build requires `libasound2-dev` and `pkg-config`.

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example gpt_live --features local-audio -- --local
```

Speak when the call is ready. Ask a follow-up after the first reply. Ctrl-C closes the session and releases both devices. Use `--local-mock` for microphone echo without an account. Use `--local-replay` or `--local-replay-mock` to speak three seconds before the session opens and replay that phrase from a microphone mark. The example opens the system default input and output. To select a device, set `AUDIO_INPUT_DEVICE` or `AUDIO_OUTPUT_DEVICE` to its exact CPAL name or ID. With headphones, the microphone stays open during playback so you can interrupt. Set `MUTE_MIC=1` when using speakers to mute capture while audio plays.

For a small RoomKit application, start with the [order conversation](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/voice/gpt_live/order_conversation.rs).
It registers a skill and a tool on a realtime voice channel, attaches the channel to a room,
and starts a microphone session. Run it with your headset and `OPENAI_API_KEY` set.

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features local-audio --example realtime_voice_local_openai_live --features local-audio
```

Ask “Where is my order?” in your language. When asked for its number, say **1042**.
The terminal prints `get_order_status(1042) -> shipped` and you should hear that status
in your language. Order **0073** is processing. An unknown four-digit number returns
`not_found`. The two orders are local demo data. The full example’s `gpt_live --local-orders` runs the same conversation.

For open-microphone playback on speakers, try the same conversation with acoustic echo cancellation:

```sh
AEC=webrtc MUTE_MIC=0 cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --release --features webrtc-aec --example realtime_voice_local_openai_live
```

Ask about 1042, then interrupt the answer to ask about 0073. Set `AEC=0`
to compare on the same device. Device timestamps supply the delay unless
`AEC_DELAY_MS` sets a fixed delay of 1–500 milliseconds.

To open a call with a spoken phrase, try the [wake word example](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/voice/wake_word/main.rs).
A local French recognizer waits for the phrase, and GPT-Live hears nothing before it:

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --release --features webrtc-aec,sherpa-onnx --example wake_word -- "salut marcel"
```

Say “Salut Marcel, quelle est la capitale du Canada ?” in one breath. The call stays open for
what follows. It ends when you say goodbye or have not spoken for 30 seconds (`QUIET_SECONDS`), and
the recognizer listens again. `OPENAI_LIVE_VOICE` selects the voice and `VOICE_STYLE` describes how
it should sound. Set `SPOTIFY_CLIENT_ID` and `SPOTIFY_CLIENT_SECRET` to ask
for music too. The example's header explains how to create them. The first run downloads the
recognizer (57 MB), whose weights are for [noncommercial use](crates/roomkit-providers-sherpa-onnx/README.md#wake-phrases).

For a photo conversation on OpenAI Realtime, use a headset and a local PNG or JPEG:

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features local-audio --example realtime_voice_openai_image -- ./photo.jpg
```

Set `OPENAI_API_KEY` as for the order example. The model describes the photo,
then you can ask a spoken follow-up in the same session. `IMAGE_PROMPT` changes
the question and `OPENAI_REALTIME_MODEL` selects the model.

The [order-status skill](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/voice/gpt_live/skills/order-status/SKILL.md) guides the
conversation. The [Rust handler](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/voice/gpt_live/orders.rs) supplies the status.
To run a standalone copy, place the skill at `skills/order-status/SKILL.md` beside the binary.

## Standalone speech examples

### Talk to a local LFM3 model with Deepgram and ElevenLabs

The [minimal voice channel example](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/voice/voice_channel/main.rs) puts a headset and one AI channel in a room. Export `DEEPGRAM_API_KEY` and `ELEVENLABS_API_KEY`, then run:

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features webrtc-aec --example voice_channel
```

The example loads [LiquidAI LFM3-1.7B](https://huggingface.co/LiquidAI/LFM3-1.7B-GGUF) locally through llama.cpp before it opens the microphone. The first run downloads the server and Q4_K_M weights if needed. Set `LLM_MODEL` to a local GGUF path or a Hugging Face reference to use another model. Set `LLM_SERVER_BINARY` to a compatible llama-server executable when the local conversation model needs a newer build. For an existing llama.cpp chat server, set `LLM_BASE_URL` to its API base including `/v1` and `LLM_MODEL` to its served alias. The background model keeps its own runtime configuration. Set `LLM_PROVIDER=anthropic` and export `ANTHROPIC_API_KEY` to use Claude Haiku instead. Set `LLM_PROVIDER=meta` with `META_API_KEY` for Muse Ember. Recognition and synthesis remain independently selectable.

The example calls `voice.say()` to speak a greeting through ElevenLabs. Set `VOICE_GREETING` to choose the words. Then speak normally. The AI channel streams its reply into synthesis.

WebRTC echo cancellation is enabled by default in this build. Speak over a reply to interrupt it. Use `AEC=0` to disable cancellation with headphones. Set `AUDIO_INPUT_DEVICE` or `AUDIO_OUTPUT_DEVICE` to select a device by name. Recognition defaults to French with Deepgram Nova-3. Set `STT_LANGUAGE` to choose another language.

Select recognition and synthesis independently with `STT_PROVIDER` and `TTS_PROVIDER`.
The voice channel selects the synthesis strategy with `VoiceChannelOptions.tts_mode`.
In the default `TtsMode::Auto`, Phonon, Pocket TTS, Sherpa-ONNX and llama.cpp
use RoomKit's `StreamingTtsAdapter`. The channel runs its filters and hooks
first. Each approved sentence starts one synthesis request. Playback can
begin while the model is still writing. Select `TtsMode::Batch` to send the
complete reply once. A direct `say` call also takes complete text.

Gradium and ElevenLabs keep their native text streams where enabled.
ElevenLabs waits for the whole reply when streaming is disabled or the
model lacks a streaming socket. The local providers retain
`synthesize_stream_input` for callers passing raw token fragments outside a
channel. In a channel use `Auto` or `Adapted` for these providers. `Native`
requires a provider that advertises streaming text input.

To run speech synthesis on another machine with llama-server, select `TTS_PROVIDER=llamacpp`,
set `TTS_BASE_URL` to its API base including `/v1`, and set `TTS_MODEL` to its speech model alias.
For Drama 3, set `TTS_REFERENCE_WAV` to a speaker sample with its matching `.txt` transcript.
Use `STT_PROVIDER=llamacpp`, `STT_BASE_URL` and `STT_MODEL` for a realtime transcription server.
Set `CLASSIFIER=llamacpp` or `CLASSIFIER=mlx` for a local decision model or select another [decision classifier](#decision-classifiers) for the speaking policy.
See the [llama.cpp provider examples](crates/roomkit-providers-llamacpp/README.md#speech-from-an-http-server).

For an entirely local conversation in French, install the [recognizer and Kokoro](crates/roomkit-providers-sherpa-onnx/README.md)
or [Pocket TTS](crates/roomkit-providers-pocket-tts/README.md). Set `LLM_MODEL` to the path of your downloaded GGUF for offline use.

```sh
STT_PROVIDER=sherpa-onnx STT_LANGUAGE=fr TTS_PROVIDER=pocket VOICE_VAD=energy \
  cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features webrtc-aec,sherpa-onnx --example voice_channel -- --profile
```

Replace `TTS_PROVIDER=pocket` with `TTS_PROVIDER=sherpa-onnx` to use Kokoro.
Use `TTS_PROVIDER=phonon` for [Phonon](crates/roomkit-providers-phonon/README.md)
with a cached French 40M model. Set `TTS_VOICE=Noémie` if the voice is cached.
Set `VOICE_OUTPUT_GAIN_DB=-6` to attenuate synthesized speech before it reaches the speaker.
To hear the difference, run `--compare-output-gain new-file.wav` with the local Pocket model installed. The WAV plays one synthesis at its original level and again at −6 dB after a one-second pause.

Run `--sample-local-tts output.wav` to hear the chosen voice say the same French sentence without opening the microphone.

For local Cohere recognition, set `STT_PROVIDER=transcribe-cpp` and point
`STT_MODEL` at a compatible GGUF. See the [build and device settings](crates/roomkit-providers-transcribe-cpp/README.md#build-and-select-a-device).

For local French recognition, use `STT_PROVIDER=sherpa-onnx` with the
[model selection and native build instructions](crates/roomkit-providers-sherpa-onnx/README.md#french-speech-recognition).
Use `STT_PROVIDER=gradium` with ElevenLabs, `DEEPGRAM_MODEL=flux-general-multi TTS_PROVIDER=gradium`
with Deepgram Flux, or `STT_PROVIDER=gradium TTS_PROVIDER=gradium` for both.
Export `GRADIUM_API_KEY` when either uses Gradium and `GRADIUM_VOICE_ID` for a specific voice.
The [Gradium provider guide](crates/roomkit-providers-gradium/README.md) covers turn settings.

For local microphone noise suppression, build the example with `--features webrtc-aec,sherpa-onnx`,
install the [DPDFNet2 model](crates/roomkit-providers-sherpa-onnx/README.md), and set `DENOISE=dpdfnet`.
For a second person speaking near the microphone, select `DENOISE=voxlock`
and install the [VoxLock weights](crates/roomkit-providers-sherpa-onnx/README.md#voxlock-speaker-isolation).
Run `voice_channel --enrol` once and read the displayed passage aloud. The example saves your microphone reference in `~/roomkit-audio/references/voxlock.wav` and reuses it on later runs. You can select a different WAV with `VOXLOCK_VOICE_SAMPLE`. If the reference is missing, the example warns and continues without speaker isolation.
Alternatively, set `VOXLOCK_ENROLLMENT=auto` to learn the voice in each conversation. Speak alone for the first three seconds of detected speech. The saved WAV is used again when you switch back to `saved` (the default).
To keep the nearest voice without recording a reference, build with the `nearfield` feature,
download `nearfield-fast-v2.3.1` and set `DENOISE=nearfield`. See the [Nearfield guide](crates/roomkit-providers-nearfield/README.md) for its two models and limits.
Every denoiser processes audio before local VAD or provider-driven STT.

Set `VOICE_AGC=simple` to use RoomKit's reference controller, or `VOICE_AGC=webrtc`
to use the local-audio provider's WebRTC AGC2 (build the example with `webrtc-agc`).
Both adjust microphone levels before denoising, VAD and recognition.
With `DEBUG_TAPS_DIR=./debug_audio`, listen to the same passage in `01_raw` and
`03_post_agc` to compare the gain. Live `--diarization` accepts the same capture settings. Add
`DENOISE=dpdfnet` and compare `03_post_agc` with `04_post_denoiser` to hear
the effect of noise reduction on that take. With denoising off, both contain the same samples.

To listen to the same microphone take on both sides of the denoiser, set
`DEBUG_TAPS_DIR=./debug_audio` alongside `DENOISE=dpdfnet`, `DENOISE=voxlock` or `DENOISE=nearfield`. The example prints
a fresh take directory. `headset_01_raw.wav` contains microphone audio after
the transport AEC. `headset_04_post_denoiser.wav` contains the matching audio
sent to VAD or STT, including the model's processing delay. Stop with Ctrl+C
and open either WAV in an audio player. With a local VAD, the same directory contains
files named `headset_05_post_vad_speech_001.wav`, `headset_05_post_vad_speech_002.wav`
and so on, one per completed
speech segment. Each contains the accumulated audio from the detector, including
any padding it kept. A pause can end a segment before the conversational turn ends.

With voice playback enabled, the same take includes `headset_06_outbound_raw.wav`
before postprocessing and `headset_07_outbound_final.wav` after it, both before
transport resampling. To listen without a microphone, set `DEBUG_TAPS_DIR` and run
`voice_channel --compare-output-gain NEW.wav` with the French Pocket TTS model installed.
The comparison plays one synthesis twice with a one-second pause and a 6 dB attenuation.

The voice example can tell the model where the caller interrupted its previous replies. `VOICE_CUT_NOTE=brief` explains it in the system prompt (the llama.cpp default). `full` uses the standard RoomKit turn note (the hosted model default). `off` omits the explanation and the playback markers from the model’s input. Interruption and playback records still work in every mode. Local voice generation requests thinking off with a zero-token reasoning budget.

To add a local background reasoning model, set `VOICE_REASONING_MODEL=Qwen/Qwen3-4B-GGUF:Q4_K_M`
or pass the path to a tool-capable GGUF. The example starts a second llama.cpp server on the
first delegation. Both models must fit the machine. LFM3 stays on the headset and can answer
another question while the specialist works. You can also ask for a second city. Each lookup runs
in its own task room and can return before an earlier lookup. With the local voice model, the
specialist receives the exact transcript and up to three recent messages for follow-up questions.
When this specialist is hosted, those messages and the delegated transcript reach its provider. The local voice model keeps the record of earlier tool calls and receives each returning result independently. The specialist uses the configured recognition language for its answer. RoomKit waits for active playback before returning a result to the voice assistant. With
`--profile`, the example logs delegation, the weather lookup and task completion.

Try “What is the weather in Quebec City, Canada?” followed by “While you check, what is two plus
two?” The specialist can fetch current conditions and a two-day forecast. With `VOICE_REASONING_PROVIDER=anthropic`, the specialist instead uses Claude Sonnet with adaptive thinking and medium effort. Set `LLM_PROVIDER=anthropic` as well to put Claude Haiku on the headset with thinking disabled. Export `ANTHROPIC_API_KEY` for either Anthropic role. Set `VOICE_REASONING_PROVIDER=meta` with `META_API_KEY` for a Muse Spark specialist at medium effort. `LLM_MODEL` and `VOICE_REASONING_MODEL` override their respective models. A hosted conversation model receives the transcript and the returned answer. A hosted specialist receives the delegated request and its tool results. Recognition and synthesis can both run locally.

The headset uses the provider selected by
`LLM_PROVIDER` (llama.cpp by default). The weather tool sends the place name and optional country to [Open-Meteo geocoding](https://open-meteo.com/en/docs/geocoding-api)
and its coordinates to the [Open-Meteo Weather API](https://open-meteo.com/en/docs). The public
non-commercial endpoint used by this example needs no API key.

The example sets `VoiceChannelOptions::tts_filter` to the shared
[`SpokenMarkdown` filter](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/shared/spoken_markdown.rs). It removes
emphasis markers and divider lines, joins verse lines, and gives paragraphs and
list items a spoken pause. For llama.cpp, the example also removes inline `<think>` blocks and stray closing tags as text streams in. The room keeps the original model text. For French Pocket, select
`TTS_VOICE=estelle` (default) or `TTS_VOICE=fabien`. For Kokoro, select
`TTS_PROVIDER=sherpa-onnx TTS_VOICE=ff_siwis`.

Set `VOICE_TRACE_TEXT=1` with `--profile` to show the microphone transcript accepted for each turn (`STT`) and the streamed reply text passed to synthesis (`LLM -> TTS`). Each speaker stream has its own ID. Text is printed in short lines as synthesis consumes it, including unfinished text when a reply is interrupted.

Set `VOICE_VAD=energy` for energy-based detection or `VOICE_VAD=ten` for neural speech detection after echo cancellation and optional denoising. TEN-VAD uses the same native Sherpa-ONNX build as Kroko. Install its model with `cargo run --release --locked -p roomkit-providers-local-models -- download ten-vad`.
For TEN-VAD, `TEN_VAD_THRESHOLD=0.5` raises the speech probability required for onset from its default of 0.35.
The local detector ends a turn after 500 ms of silence. Each utterance opens its own recognition stream.
In `--profile`, “Local speech start” and “Local speech end” mark the boundaries used by the channel.
With local VAD, build the example with the additional `smart-turn` feature and set `VOICE_TURN_DETECTOR=smart-turn` to judge whether the speaker has finished. The default silence wait after an incomplete decision is 1500 ms. The profile prints each decision, inference time and release after silence. See the [Smart Turn provider](crates/roomkit-providers-smart-turn/README.md) for model and runtime setup.

Set `VOICE_BACKCHANNEL=phrases` to enable semantic interruption during playback with any recognizer. Ask for a story and say “okay” while it plays. The reply continues and `--profile` prints “Backchannel acknowledged”. Add `VOICE_TRACE_TEXT=1` to see the words that triggered the decision, which can come from a partial transcript. Say “okay, but why?” or “wait” to take the floor. During silence, “okay” starts a normal turn. The phrase detector runs locally and recognizes English and French. This example waits for recognized words before interrupting, including when STT returns only a final transcript. Unset the option or use `off` for the default interruption behavior.

Unset `VOICE_VAD` to use the recognizer's continuous turn detection.

To profile an interrupted greeting, start a fresh process with `--profile`. Speak over the greeting, then ask the same short question twice more in that session. Each line uses milliseconds on the same monotonic clock. At startup, Deepgram reports its model and endpoint settings.

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features webrtc-aec --example voice_channel -- --profile
```

- `handshake_ms` measures the Deepgram WebSocket opening after the first mic block. Compare its completion timestamp with caller speech; it can overlap the greeting. The connection normally serves multiple turns.
- `last_word_write_to_endpoint_ms` measures from the local WebSocket write containing the recognizer's last word end to receipt of its end-of-turn signal. It includes the silence and network delay. A recognizer that omits word times leaves this field out. The gap between this endpoint and RoomKit accepting the transcript shows any additional local wait.
- `room_to_text_ms` measures from the accepted transcript to the first nonblank model text consumed by the TTS provider. With Anthropic, `request_to_text_ms` ends at Claude's first nonempty text delta. `playback_wait_ms` shows any wait to start the reply stream. `tts_to_pcm_ms` covers the selected TTS connection and synthesis to the first PCM chunk. Greeting PCM is labeled separately.
- With a background model, `request_to_first_token_ms` measures each model request up to its first text or reasoning token. The generation ID connects the metric to the caller or task result. After the first result starts returning, the TTS provider can receive either source. The profile then reports TTS and playback timings by stream and omits microphone-to-speaker timings that it cannot attribute.
- `pcm_to_output_ms` ends at the first device callback observed with newly rendered reply samples. `last_mic_sound_to_output_ms` estimates the perceived pause using the last post-AEC microphone block above −40 dBFS. Noise and residual echo can move that estimate. `room_to_output_ms` starts at the accepted transcript.

To hear a proactive reminder, run the same example with `--reminder` and ask for a short poem.
When the first reply reaches the speaker, the application calls `kit.deliver()` with
`WaitForIdle`. After playback and a one-second buffer, the assistant tells you your tea is ready
in the language of the conversation. The idle wait is capped at two minutes. The terminal shows the caller’s transcript, the assistant’s response, interruptions and speaker playback. Keep talking after the reminder or press Ctrl+C to quit. The [delivery call](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/voice/voice_channel/reminder.rs)
sets the voice channel as the transport and addresses the assistant.

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features webrtc-aec --example voice_channel -- --reminder
```

The [local voice agent](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/voice/voice_local_agent/main.rs) uses Deepgram Nova-3
to transcribe live microphone audio, Claude Haiku 5.5 to answer in a RoomKit room, and
Eleven v4 Turbo to speak it. The microphone and speaker attach to the room through [`VoiceChannel`](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/voice/voice_local_agent/voice.rs). It groups stable transcript segments at the recognizer’s speech boundary and interrupts playback when the caller speaks. The terminal displays each sentence as the channel
forwards it to ElevenLabs. Short fragments can wait for the next sentence
or the end of the reply. Audio plays
while Claude is still writing, over one WebSocket per reply. The room keeps
the conversation history until you exit.

To try RoomKit's speaking policy offline, run the [three-turn demo](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/voice/voice_local_agent/speaking_demo.rs).

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features local-audio --example voice_local_agent -- --demo-speaking
```

The demo supplies three final transcripts and scripts the classifier's answers.
The agent listens when asked, keeps the next speaker message in the room, and
answers a direct question using that message as context. The terminal shows
each decision. Only the third turn calls the mock language model and speech
output. This mode runs without API keys, a microphone or a speaker.

Export `DEEPGRAM_API_KEY`, `ANTHROPIC_API_KEY` and `ELEVENLABS_API_KEY`.
On Debian or Ubuntu the native audio build needs `pkg-config` and `libasound2-dev`. Run from the repository root:

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features webrtc-aec --example voice_local_agent
```

To let Jev decide when Claude speaks, also export `TYPESAFE_API_KEY` and run:

```sh
CLASSIFIER=jev cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features webrtc-aec --example voice_local_agent
```

Try “Claude, just listen for now”, then “The meeting is in the library”,
then “Claude, where is the meeting?” The room keeps the first two turns
as context. Each decision prints its reason and elapsed time.

To route spoken replies between two Claude models, set `ANTHROPIC_COMPLEX_MODEL`.
Routing uses Jev by default. Set [`CLASSIFIER`](#decision-classifiers) to choose another provider. The classifier judges complexity
in the same request as the speaking decision. The terminal prints the decision
time and, for spoken turns, the selected model.

```sh
ANTHROPIC_COMPLEX_MODEL=claude-sonnet-5-5 cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features webrtc-aec --example voice_local_agent
```

Try “Claude, what is the capital of France?” and then “Claude, compare the
trade-offs of taking the train or driving to the meeting.” Simple requests
use `ANTHROPIC_MODEL` (Haiku by default). Complex requests use the second
model. Both see the same room history. A silent turn skips generation and
synthesis. If a speaking turn has no complexity judgment, it uses the
simple model. A failed judgment while the agent is listening keeps it silent.

To choose a provider independently for each route, copy
[`routing.local.json`](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/voice/voice_local_agent/routing.local.json) and set
the GGUF path for your local llama.cpp model. This configuration sends greetings
and factual questions to the local model and requests for advice or explanations
to Sonnet. Both routes accept `llamacpp`, `anthropic` or `openai`.
Configure the [classifier](#decision-classifiers) and each hosted reply model
(`ANTHROPIC_API_KEY` or `OPENAI_API_KEY`). The classifier receives the conversation for its
decision, including turns answered locally. You can set the optional local
`binary` path to use your own llama.cpp installation. The first local turn starts
`llama-server` and loads the model. Set `"gpu_layers": 0` on a local route to run it on the CPU.

```sh
export MODEL_ROUTING_CONFIG=/path/to/routing.local.json
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features webrtc-aec --example voice_local_agent -- --text
```

Type one turn per line and press Ctrl+D to exit. Try “What's the capital of
France?” and “My team keeps missing deadlines. What would you change?”
The terminal prints the selected provider and model before each reply.
Run the same command without `-- --text` to use the microphone and ElevenLabs.
Both inputs use the same room delivery and routing code. Text mode needs only
the classifier and selected models' credentials.

The JSON file takes precedence over `ANTHROPIC_MODEL` and
`ANTHROPIC_COMPLEX_MODEL`. Its optional `instructions` field replaces the classifier's
rule for choosing between `simple` and `complex`. For example, “Use complex
for any support question about billing” lets an application set its own
threshold. The optional `reasoning_effort` applies to both routes. Omit it
to use each model’s default, including for models that do not accept effort.
When `instructions` is omitted, the rule sends requests for advice, explanations,
diagnosis, comparisons and plans to the complex model.

When `Listening` appears, speak normally. By default, Nova-3 detects the pause at
the end of your utterance after 600 ms of silence, or a 1.2 s gap after the last
finalized word when background sound masks the silence. The microphone stays open while
Claude answers and ElevenLabs plays. Speak over the reply to stop playback and
use your words as the next turn. With speakers,
WebRTC cancels the rendered audio and the agent checks partial words for
residual echo. With headphones, set `AEC=0` to interrupt on speech onset.
Interrupting also stops the model turn and synthesis. Claude's next turn sees how far the interrupted reply played. Press Ctrl+C to quit.

The built-in Claude configuration requests low reasoning effort. It prints the
selected model, effort and local setup time at startup. At each turn, the
timestamp beside the assistant is the wait from when the conversation loop picks up the
completed transcript (`turn ready`) to the first text sent for synthesis. A turn received during
the previous reply can spend time in the queue before this clock starts.
The timing line also shows the wait from that text to the first ElevenLabs
audio, from that audio to the first observed speaker render, and the total from
turn pickup to that render. A missing milestone reads `n/a`.
Speaker timing uses the native audio callback and counts samples rendered for the current turn. Hardware output latency is outside this measurement.

The `Input` line measures sound in the local PCM fed to recognition, after
echo cancellation when enabled. Each Deepgram endpoint starts a new measurement
window. The first offset measures when sound began relative to the previous
utterance boundary, or to initial listening for the first turn. The next two values show the time from first to last sound and the
quiet audio between the last sound and the endpoint.
The meter checks 10 ms blocks at -40 dBFS RMS. Background noise and residual
echo can cross that threshold, and quiet speech can fall below it.

The `Deepgram` line independently shows how much audio was fed after the last
finalized word when the endpoint arrived. Waiting before speaking is excluded
from this figure. Both lines use input sample time and are shown for endpoints
read directly from recognition. The word gap requires a word timestamp.

To compare pause thresholds, run with `DEEPGRAM_ENDPOINTING_MS=300` and
`DEEPGRAM_TRACE_ENDPOINTS=1`. The trace prints the provider signal for each
boundary, including boundaries the room may later discard as echo. Signals received while the assistant is printing a reply appear on stderr after its text ends. Input timing lines stay on stdout and follow the same rule. A `speech_final` result comes from
endpointing. `UtteranceEnd` marks a gap after finalized words. The defaults
are 600 ms for silence and 1200 ms for the word gap. Adjust the latter independently with `DEEPGRAM_UTTERANCE_END_MS`.
Shorter intervals can also split an intentional pause within a sentence.

To use Deepgram Flux for conversational turn detection in French, run the same
agent with `DEEPGRAM_MODEL=flux-general-multi`. Flux decides when the speaker
has finished a thought. Its `EndOfTurn` event starts one Claude reply.
Set `DEEPGRAM_TRACE_ENDPOINTS=1` to see what triggered it (model, timeout or
manual finalization at the end of input). Tune Flux with
`DEEPGRAM_EOT_THRESHOLD` (default 0.7, range 0.5–1.0) and
`DEEPGRAM_EOT_TIMEOUT_MS` (maximum silence, default 5000 ms).
A lower threshold can respond sooner and can cut off a speaker who pauses.

Recognition defaults to French. Set `STT_LANGUAGE=en` for English.
`AUDIO_INPUT_RATE` defaults to 16000. Set it to a rate your microphone
supports, such as 48000. Use `DEEPGRAM_MODEL`, `ANTHROPIC_MODEL`,
`ELEVENLABS_MODEL_ID` or `ELEVENLABS_VOICE_ID` to select another model or voice.

Append `-- --pcm question.pcm` to send one recording and hear its reply.
The file must contain little-endian signed 16-bit mono PCM at 16 kHz.
The player adds one second of quiet to the input. When comparing longer
endpoint delays, include enough trailing silence in the recording for a live
boundary to arrive before the stream closes.

### ElevenLabs speaker synthesis

With `ELEVENLABS_API_KEY` exported and FFmpeg's `ffplay` on the path, speak a sentence on the default output device:

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example tts_elevenlabs_speaker -- "Hello, this is RoomKit."
```

The example uses Eleven v4 Turbo for low-latency playback. Set `ELEVENLABS_MODEL_ID` to try another model or `ELEVENLABS_VOICE_ID` to select a voice. Use `--stdout` to write raw 16 kHz mono PCM16. [ElevenLabs provider and example](crates/roomkit-providers-elevenlabs/README.md)

### Deepgram microphone transcription

Speak into your default microphone to see the partial and final transcripts. Set
`DEEPGRAM_API_KEY` in your environment and choose a language with `STT_LANGUAGE`.

```sh
STT_LANGUAGE=fr cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features microphone --example stt_deepgram_mic
```

Press Ctrl+C to finish the phrase. The [example](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/voice/stt_deepgram_mic/main.rs) uses RoomKit’s `SttProvider` interface.

## Development

```sh
make all            # formatting, lints, tests, examples, docs and dependency policy
make msrv           # the minimum supported Rust version
make python-check   # the Python package: lints, a wheel and a source distribution, tests
```

See [CONTRIBUTING.md](CONTRIBUTING.md) for the environment, the checks and
the project's rules, and [SECURITY.md](SECURITY.md) to report a
vulnerability.

## License

[MIT](LICENSE).

`roomkit-providers-http` is `MIT AND Unicode-3.0`: it holds a list derived
from Unicode data, under the Unicode License V3, which the crate ships as
its [`LICENSE-UNICODE`](crates/roomkit-providers-http/LICENSE-UNICODE).

The Python package's own code is MIT. Its wheel links the crates of this repository,
RoomKit's Rust core and the crates they depend on, a few of which are under no license it could take
them under in place of their own: the wheel is
`MIT AND Unicode-3.0 AND Apache-2.0 AND BSD-3-Clause AND CDLA-Permissive-2.0 AND ISC AND Zlib`,
and ships the notices of every crate its extension is built from
(`roomkit_providers/licenses/native_dependencies.txt`).

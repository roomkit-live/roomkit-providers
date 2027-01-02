# RoomKit Providers

[![CI](https://github.com/roomkit-live/roomkit-providers/actions/workflows/ci.yml/badge.svg)](https://github.com/roomkit-live/roomkit-providers/actions/workflows/ci.yml)
[![PyPI](https://img.shields.io/pypi/v/roomkit-providers)](https://pypi.org/project/roomkit-providers/)
[![Python 3.12+](https://img.shields.io/badge/python-3.12%2B-blue.svg)](https://pypi.org/project/roomkit-providers/)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)][license]

**Connect your [RoomKit](https://github.com/roomkit-live/roomkit) conversations to the models, voices and messaging services you choose.**

RoomKit runs the conversation: rooms, channels and agents. RoomKit Providers
connects it to the outside, from a hosted language model to a phone number or
a speech engine on your laptop. Most providers are written once in Rust, and
you can use them from Python or from Rust.

[Install](#install) · [Quick start](#quick-start) · [Providers](#what-you-can-connect) · [Examples](#examples) · [Documentation](#documentation) · [Contribute](#contribute)

## Install

```sh
pip install roomkit-providers
```

You need Python 3.12 or later, on Linux (x86_64 or arm64, glibc 2.34 or later)
or on a Mac with Apple silicon and macOS 26 or later. RoomKit is installed with
the package. For other systems, [build it from source][install].

A few providers need an extra, for example
`pip install "roomkit-providers[local-audio]"` for a microphone. The
[provider catalogue][providers] says which.

## Quick start

Ask a model a question. This example uses OpenAI, with your key in
`OPENAI_API_KEY`:

```python
import asyncio
import os

from roomkit.providers.ai import AIContext, AIMessage
from roomkit_providers.llm.openai import OpenAI, OpenAIConfig


async def main() -> None:
    provider = OpenAI(OpenAIConfig(api_key=os.environ["OPENAI_API_KEY"], model="gpt-6-luna"))
    question = AIMessage(role="user", content="What is a chat room? One sentence.")
    try:
        answer = await provider.generate(AIContext(messages=[question]))
        print(answer.content)
    finally:
        await provider.close()


asyncio.run(main())
```

To put the model in a room, give the same provider to a channel. To change
vendor, change the provider. The rest of your application stays the same.

```python
from roomkit import AIChannel, RoomKit
from roomkit.channels import SMSChannel
from roomkit_providers.llm.anthropic import Anthropic, AnthropicConfig
from roomkit_providers.sms.twilio import TwilioConfig, TwilioSMS

model = AnthropicConfig(api_key="...", model="claude-sonnet-5-6")
phone = TwilioConfig(account_sid="...", auth_token="...", from_number="+15145551234")

kit = RoomKit()
kit.register_channel(AIChannel("assistant", provider=Anthropic(model)))
kit.register_channel(SMSChannel("sms", provider=TwilioSMS(phone)))
```

The [RoomKit documentation](https://www.roomkit.live/docs/) explains rooms,
channels and agents.

## What you can connect

| To | With |
| --- | --- |
| **[Language models][llm]** | Anthropic, Azure OpenAI, Bedrock, Cerebras, DeepSeek, Gemini, Kimi, LiteLLM, Meta, MiniMax, Mistral, OpenAI, OpenRouter, PolarGrid, Qwen, Vercel, Vertex AI, xAI |
| **[Models on your machine][llm]** | llama.cpp, Muse Inference, Ollama, Uzu, vLLM |
| **[Speech recognition][stt]** | Azure, Deepgram, Gemini, Gradium, Inworld, Meta, Qwen, Rime, Voxtral, and locally MLX Audio, Parakeet, sherpa-onnx, TinyASR, transcribe.cpp, Vosk |
| **[Speech synthesis][tts]** | Azure, ElevenLabs, Fish Audio, Fluxions, Gemini, Gradium, Grok, Qwen, Rime, Voxtral, and locally NeuTTS, Phonon, Pocket TTS, Qwen3-TTS, sherpa-onnx, Vui, ZONOS3 |
| **[Realtime voice][realtime]** | Amazon Nova Sonic, Anam, Deepgram, ElevenLabs, Fish Audio, Gemini Live, GPT-Live, Grok, Meta, OpenAI Realtime, PersonaPlex, Qwen Audio Live, Rime Prism, Soniox |
| **[Images and vision][images]** | Apple Vision, Azure, Gemini, Meta, OpenAI, OpenRouter, xAI |
| **[Messaging][messaging]** | Buzz, Discord, email, HTTP webhooks, Messenger, RCS, SMS, Teams, Telegram, WhatsApp |
| **[Calls and video][transports]** | Browsers, SIP, LiveKit, Twilio, WebTransport, microphones, webcams, recording, overlays |
| **[Audio processing][pipeline]** | Echo cancellation, gain, noise reduction, voice activity, end of turn, speaker labels, wake phrases |
| **[Decisions][classifiers]** | Gemini, Jev, llama.cpp, MLX, OpenAI, System One |
| **[Storage and operations][storage]** | SQLite, PostgreSQL, Redis, OpenTelemetry, Pyroscope, [live audio monitoring](#see-what-happens-in-a-call) |

The [provider catalogue][providers] gives the Python import and the Rust crate
of each one. Something missing? [Propose a provider][issues].

## Use it from Rust

The providers written in Rust are crates of this repository. They are not on
crates.io yet: depend on a release tag, with the RoomKit revision that release
uses.

```toml
[dependencies]
roomkit-ai = { git = "https://github.com/roomkit-live/roomkit-rs", rev = "ed3f142f2fc3da66251974d44c822520dee9302c" }
roomkit-providers-openai = { git = "https://github.com/roomkit-live/roomkit-providers", tag = "v0.33.0" }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

```rust
use roomkit_ai::{AiContext, AiMessage, AiProvider, AiRole};
use roomkit_providers_openai::{OpenAi, OpenAiConfig};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = OpenAiConfig::new(std::env::var("OPENAI_API_KEY")?, "gpt-6-luna");
    let provider = OpenAi::new(config)?;
    let question = AiMessage::new(AiRole::User, "What is a chat room? One sentence.");
    let context = AiContext { messages: vec![question], ..AiContext::default() };
    let answer = provider.generate(&context).await?;
    println!("{}", answer.content);
    Ok(())
}
```

You need Rust 1.94.1 or later. A few crates need a newer version or a system
library: see their README.

## Examples

[roomkit-examples](https://github.com/roomkit-live/roomkit-examples) holds
complete programs, from a first agent to a voice call with a camera. These two
start their own local server and need no account:

```sh
git clone https://github.com/roomkit-live/roomkit-examples
(cd roomkit-examples/python && uv run --locked --extra providers python -m agents.providers.roomkit_agent)
(cd roomkit-examples/rust/providers && cargo run --locked --example openai_agent)
```

The [example index][examples] sorts them by topic. For voice agents, start with
the [voice and video examples][voice-examples].

### See what happens in a call

`AudioTelemetry` sends a copy of the call audio to a monitor while the call
runs. [Audio Telemetry Engine][engine] is an open source one: its **Monitor**
tab shows levels, clipping, pauses and overlapping speech for each side of the
call. [Start it on your machine][engine-start], open <http://127.0.0.1:8000>
and select **Monitor**. Then send a mono 16-bit WAV file at playback speed:

```python
import asyncio
import wave

from roomkit_providers.audio_telemetry import AudioTelemetry


async def main() -> None:
    with wave.open("call.wav") as wav:
        rate = wav.getframerate()
        track = AudioTelemetry("http://127.0.0.1:8000/v1/ingest", "demo", "caller", rate)
        try:
            while pcm := wav.readframes(rate // 50):
                if not track.push_pcm(pcm, rate):
                    break
                await asyncio.sleep(0.02)
        finally:
            await track.close()


asyncio.run(main())
```

For a live call, [connect one track to each side of a voice channel][monitoring].
The [console example][monitoring-example] sends two voices without a microphone
or an API key, and can also monitor a Gemini Live conversation. Any receiver
that accepts `audio/L16` over HTTP works. It gets the raw audio, so only use one
you trust.

## Documentation

| Guide | What it covers |
| --- | --- |
| [Provider catalogue][providers] | Every provider, its Python import and its Rust crate |
| [Python guide][python] | Installation, configuration, streaming, errors and each provider |
| [Voice and video examples][voice-examples] | Voice agents to run in a browser, with a headset or with a webcam |
| [Decision classifiers][classifiers] | Choosing when an agent speaks and which model answers |
| [Storage and shared state][storage] | SQLite, PostgreSQL and Redis |
| [WhatsApp Personal][whatsapp] | Messages and calls with a linked device |
| [Architecture][architecture] | How the repository is built |
| [Changelog][changelog] | What changed in each version |

The project has not reached version 1.0. A new minor version can change a
default or a name: read the changelog before you upgrade.

## Contribute

Contributions are welcome, from a typo to a new provider.

- **Report a bug or propose a provider** in the [issues][issues].
- **Send a change** after reading the [contributing guide][contributing]. It
  covers the setup and the checks. The tests run offline: you need no account
  and no key.
- **Report a vulnerability** in private, as the [security policy][security]
  explains.

Everyone who takes part follows the [code of conduct][conduct].

## License

RoomKit Providers is under the [MIT license][license]. The Python wheel also
contains third-party libraries, whose [notices][notices] ship with it. Models
and services have their own terms.

[architecture]: https://github.com/roomkit-live/roomkit-providers/blob/main/guide/architecture.md
[changelog]: https://github.com/roomkit-live/roomkit-providers/blob/main/CHANGELOG.md
[classifiers]: https://github.com/roomkit-live/roomkit-providers/blob/main/guide/classifiers.md
[conduct]: https://github.com/roomkit-live/roomkit-providers/blob/main/CODE_OF_CONDUCT.md
[contributing]: https://github.com/roomkit-live/roomkit-providers/blob/main/CONTRIBUTING.md
[engine]: https://github.com/karmishhh/audio-telemetry-engine
[engine-start]: https://github.com/karmishhh/audio-telemetry-engine#quickstart
[examples]: https://github.com/roomkit-live/roomkit-providers/blob/main/examples/README.md
[images]: https://github.com/roomkit-live/roomkit-providers/blob/main/guide/providers.md#images-and-vision
[install]: https://github.com/roomkit-live/roomkit-providers/blob/main/guide/python.md#installation
[issues]: https://github.com/roomkit-live/roomkit-providers/issues
[license]: https://github.com/roomkit-live/roomkit-providers/blob/main/LICENSE
[llm]: https://github.com/roomkit-live/roomkit-providers/blob/main/guide/providers.md#language-models
[messaging]: https://github.com/roomkit-live/roomkit-providers/blob/main/guide/providers.md#messaging
[monitoring]: https://github.com/roomkit-live/roomkit-providers/blob/main/guide/python.md#audio-telemetry
[monitoring-example]: https://github.com/roomkit-live/roomkit-examples/blob/main/python/realtime/README.md#monitor-both-sides-of-a-call
[notices]: https://github.com/roomkit-live/roomkit-providers/blob/main/python/roomkit_providers/licenses/native_dependencies.txt
[pipeline]: https://github.com/roomkit-live/roomkit-providers/blob/main/guide/providers.md#audio-pipeline
[providers]: https://github.com/roomkit-live/roomkit-providers/blob/main/guide/providers.md
[python]: https://github.com/roomkit-live/roomkit-providers/blob/main/guide/python.md
[realtime]: https://github.com/roomkit-live/roomkit-providers/blob/main/guide/providers.md#realtime-voice
[security]: https://github.com/roomkit-live/roomkit-providers/blob/main/SECURITY.md
[storage]: https://github.com/roomkit-live/roomkit-providers/blob/main/guide/storage.md
[stt]: https://github.com/roomkit-live/roomkit-providers/blob/main/guide/providers.md#speech-recognition
[transports]: https://github.com/roomkit-live/roomkit-providers/blob/main/guide/providers.md#voice-and-conference-transports
[tts]: https://github.com/roomkit-live/roomkit-providers/blob/main/guide/providers.md#speech-synthesis
[voice-examples]: https://github.com/roomkit-live/roomkit-providers/blob/main/guide/voice-examples.md
[whatsapp]: https://github.com/roomkit-live/roomkit-providers/blob/main/guide/whatsapp-personal/python.md

# Voice integrations

This guide covers RoomKit Providers 0.3.0. [Install the Python package](python.md#installation)
to use the Python integrations. The examples assume server-side credentials. The offline tests use
local HTTP and WebSocket peers. They verify requests, event ordering and
cancellation. Account access, audio quality and deployed model revisions
need separate verification.

## Upcoming Azure MAI recognition support

[Azure MAI STT](../crates/roomkit-providers-azure/README.md) accepts PCM
recordings and streams with local turn detection. The loopback tests cover
revised partials, final results, service failures and microphone errors.

## Upcoming Rime recognition support

[Rime STT](../crates/roomkit-providers-rime/README.md) uses one connection per
utterance. Use a local VAD for live input. The loopback tests cover detection,
revised hypotheses, microphone failures and cancellation.

## Upcoming Qwen Audio 4 support

[Qwen Audio](../crates/roomkit-providers-qwen/README.md) adds recognition,
synthesis and voice cloning. Qwen Audio Live moves to version 4. The loopback
tests cover turns, pauses in the text, reused connections, refusals and the
review of a cloned voice.

## Coverage

| Service | What an application can use | Availability in 0.3.0 |
| --- | --- | --- |
| Deepgram | Flux 1.5 automatic turns and Nova-3 recognition | Fixed version routing in Rust and exposed both through Python |
| Inworld | STT 1.5 for recorded clips and continuous turns | New Rust and Python providers |
| Soniox | Omnio speech, text, clicks, application state and functions | New Rust and Python providers |
| Fish Audio | Hosted speech, local Realtime1-Mini server or standalone turn detector | Added both local connections for Rust and Python |
| AssemblyAI | Gemma 4 31B through Chat Completions | New Rust and Python presets, streamed tool call tested locally |
| Mistral | Mini and Small file transcription, Mini Realtime and Mini TTS | New Rust providers with configurable IDs |
| ElevenLabs | Voice Design v4, agent voice flags, Dubbing v2.5 and Lipsync | Added explicit Rust and Python operations. [Eleven v4 TTS](../crates/roomkit-providers-elevenlabs/README.md) already accepts the model ID |
| Google | `gemini-live-1` and `gemini-live-duplex-1` | [Existing Gemini Live provider](python.md#gemini-live-voice) |
| OpenAI | GPT-Live 1.2 audio and direct WebRTC video | [Existing Rust provider](../crates/roomkit-providers-openai/README.md#direct-gpt-live-camera-input) with feature `live` |
| Gradium | [Full-Duplex TTS](../crates/roomkit-providers-gradium/README.md) and [offline Phonon models](../crates/roomkit-providers-phonon/README.md) | Existing implementations. Check the weight license for each offline model |
| Thinking Machines | Inkling Interaction | Preview. No public protocol verified |

## Speech recognition

```python
import os
from roomkit_providers.stt.deepgram import DeepgramSTTConfig, DeepgramSTTProvider
from roomkit_providers.stt.inworld import InworldSTTConfig, InworldSTTProvider

flux = DeepgramSTTProvider(DeepgramSTTConfig(
    api_key=os.environ["DEEPGRAM_API_KEY"],
    model="flux-general-multi-v1.5",
    language="fr",
))
inworld = InworldSTTProvider(InworldSTTConfig(
    api_key=os.environ["INWORLD_API_KEY"],
    prompts=["RoomKit"],
))

async def final_turns(recognizer, chunks):
    try:
        async for result in recognizer.transcribe_stream(chunks):
            if result.is_final and result.text:
                yield result.text
    finally:
        await recognizer.close()
```

Pass mono PCM16 chunks at a fixed rate. [Flux](https://developers.deepgram.com/docs/flux/model-versions)
requires streaming. A multilingual model sends a language hint when supplied.
The English family ignores language overrides. For recorded speech, choose
`nova-3` or [Inworld STT](../crates/roomkit-providers-inworld/README.md).
Use the encoded Inworld portal credential without the Basic prefix.

## Soniox Omnio

```python
import os
from roomkit_providers.realtime.soniox import SonioxOmnioConfig, SonioxOmnioProvider

voice = SonioxOmnioProvider(SonioxOmnioConfig(api_key=os.environ["SONIOX_API_KEY"]))

async def show_cart(session):
    await voice.set_state(session, "cart", "One coffee")
    await voice.user_event(session, "Opened checkout")
    await voice.set_state(session, "cart", None)
```

Use the session connected by the voice channel. Text sent as the user
enters the same conversation. State supplies context silently. A user event
can prompt speech. No screen capture is performed. Send only the state the
application intends to disclose. See [playback reporting and interruption
limits](../crates/roomkit-providers-soniox/README.md).

## Local Fish Audio

Start the upstream [reference server](https://github.com/fishaudio/fish-realtime/tree/main/realtime)
separately. Use `FishAudioRealtimeConfig.local()` with the existing provider
and set input and output to 24 kHz. The default loopback port is 8795.
The GPU model, speech server and weights are managed outside this package.

For detection alone, start the [ATD sidecar](https://github.com/fishaudio/fish-realtime/tree/main/realtime/atd_server).
Use one connection per call and read ticks independently of audio writes.

```python
import asyncio
from roomkit_providers.realtime.fish_atd import FishAtd

async def detect(packets, on_event):
    async with FishAtd() as detector:
        async def read():
            while (tick := await detector.next_tick()) is not None:
                for event in tick["events"]:
                    await on_event(event)

        async with asyncio.TaskGroup() as group:
            group.create_task(read())
            async for kind, value in packets:
                if kind == "pcm":
                    await detector.audio(value)
                elif kind == "playing":
                    await detector.playing(value)
            await detector.close()
```

Supply continuous 16 kHz mono PCM16 including silence, and send a boolean
when actual assistant playback starts or stops. The detector needs 15 ms of
lookahead after each 320 ms window. Close ends the live reader immediately.
A `turn_start` can interrupt playback. On `eager`, prepare a draft. Discard
it on `resumed` and play only on `turn_end`.

## AssemblyAI Gemma

Use `OpenAiConfig::assemblyai_gemma(key)` in Rust or
`OpenAI(OpenAIConfig.assemblyai_gemma(key))` from
`roomkit_providers.llm.openai` in Python. The preset selects
`assemblyai-gemma-4-31b` at the [AssemblyAI LLM Gateway](https://www.assemblyai.com/docs/llm-gateway/quickstart).
Supply an AssemblyAI key. This component handles the language and tool step
of an agent. Audio still goes through STT and TTS.

## Voxtral in Rust

[Mistral released Voxtral 3.1](https://docs.mistral.ai/resources/release-notes/2026-12-21-voxtral-3-1-audio-family/)
on December 21, 2026. The speech recognizer pins 3.1 by default. Select
3.0 explicitly to reproduce a previous transcription setup.

| Operation | Field | Default | Alternative |
| --- | --- | --- | --- |
| File transcription | `VoxtralSTTConfig.model` | `voxtral-mini-transcribe-3-1` | `voxtral-small-transcribe-3-1` |
| Live transcription | `VoxtralSTTConfig.realtime_model` | `voxtral-mini-transcribe-realtime-3-1` | `voxtral-mini-transcribe-realtime-3-0` |
| Speech synthesis | `VoxtralTTSConfig.model` | `voxtral-mini-tts-3` | `voxtral-mini-tts-3-1` |

The [Rust recognizer](../crates/roomkit-providers-mistral/README.md#voxtral-speech)
also powers [Python STT](python.md#voxtral-speech-recognition). One connection
can carry consecutive turns. The recognizer requests immediate results only
for the explicit Mini Realtime 3.1 ID.

## ElevenLabs

```python
import os
from roomkit_providers.elevenlabs import ElevenLabs

api = ElevenLabs(os.environ["ELEVENLABS_API_KEY"])

async def check_project(project_id, language_id):
    return await api.dubbing_status(project_id, language_id)
```

Every method performs a single explicit request and returns service JSON.
Creating media may incur charges. Use HTTPS source URLs accessible to the
service and provide only media you have permission to process.

| Method | Effect |
| --- | --- |
| `voice_checks(agent_id, synthetic_voice=True)` | Patches a live agent. `human_voice` is independent. Omitted flags are absent from the patch. Detection alone does not block calls |
| `design(description, text=None)` | Generates Voice Design v4 previews. Use 20–1000 characters for the description and 100–1000 for an optional sample |
| `save_voice(generated_voice_id, name, description)` | Saves a selected preview to the account |
| `dub(source_url, target_language)` | Creates a Dubbing v2.5 project with one queued language |
| `dubbing_status(project_id, language_id=None)` | Reads the project or a specific language using the returned ID |
| `lipsync(video_url, audio_url)`, `lipsync_status(lipsync_id)` | Submits a job or checks it by ID |

See the [ElevenLabs API schema](https://api.elevenlabs.io/openapi.json) for response fields.

## GPT-Live and Inkling

Enable the Rust `live` feature and set `config.model` to `gpt-live-1.2`.
The default remains 1.1. The browser owns the H.264 track and data channel
in direct WebRTC. The managed WebSocket path handles audio. The
[API model page](https://developers.openai.com/api/docs/models/gpt-live-1.2)
documents 1.2. The [system card](https://deploymentsafety.openai.com/gpt-live-1-2)
describes Quip in ChatGPT. No separate Quip API identifier was verified.

[Inkling Interaction](https://thinkingmachines.ai/news/inkling-interaction/)
is a preview. An integration would need an authenticated session protocol,
a consent-controlled screen track, interruption events and cancellable
background tool calls. No endpoint or registration is configured.

## Verification

After building and installing the checkout, run the Python loopback tests
with `python -m unittest discover -s tests/python -p test_voice_updates.py`.
They need the test dependency `websockets`. For optional live checks, set
only the relevant credential in the process environment.

| Command | Credential | What it does |
| --- | --- | --- |
| `python scripts/check-voice-access.py mistral` | `MISTRAL_API_KEY` | Lists Voxtral IDs visible to the account without generating audio |
| `python scripts/check-voice-access.py assemblyai` | `ASSEMBLYAI_API_KEY` | Makes one potentially billable streamed request for a fictitious order and checks the tool arguments. No tool runs |

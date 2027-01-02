# Python

`roomkit-providers` packages RoomKit's providers in a single Python distribution.
The model, messaging and voice providers share one native Rust extension.
The package requires CPython 3.12 or newer and `roomkit>=0.123`.

For the example commands, clone [roomkit-examples](https://github.com/roomkit-live/roomkit-examples)
alongside this checkout. The [provider index](../examples/README.md) also
links each Python program to its source in the catalogue.

See the [voice integration guide](voice-updates.md) for recognition, real-time
conversations and local turn detection.

## Installation

Install the [Python package](https://pypi.org/project/roomkit-providers/) with pip.
The wheels target Linux x86_64 and arm64 with glibc 2.34 or later, and macOS
26 or later on Apple Silicon. The Linux arm64 wheel runs on any 64-bit Armv8
CPU, a Raspberry Pi 4 included. Installation includes RoomKit, NumPy for audio
levels and the WhatsApp QR code encoder.

```sh
python -m pip install roomkit-providers
```

To build from source, run these commands from the repository root.

```sh
make python-wheel          # writes dist/roomkit_providers-*.whl
python -m pip install dist/roomkit_providers-*.whl
```

The build uses the Rust toolchain in `rust-toolchain.toml`, a C compiler,
CMake and [uv](https://docs.astral.sh/uv/), which runs maturin. Each platform's
wheel uses the stable ABI and works on CPython 3.12 and later.

For WhatsApp through Twilio, import `TwilioWhatsApp`, `TwilioConfig` and
`parse_twilio_whatsapp_webhook` from `roomkit_providers.whatsapp.twilio`.
Pass `TwilioWhatsApp(config)` to `WhatsAppChannel`. Use your WhatsApp sender
number or messaging service. Verify the signature with the public webhook
URL before parsing a request.

For [WhatsApp Personal](whatsapp-personal/python.md), import
`WhatsAppDevice` from `roomkit_providers.whatsapp.personal`. The same
installation supports text messages, contact lookup and one-to-one audio and video calls.

For local inference on Apple Silicon, install the arm64 wheel and select a model with
`UzuConfig`. The [Uzu guide](../crates/roomkit-providers-uzu/README.md) includes a runnable example.

## Sharing database connections

For a new application, import `PostgresStore` from `roomkit_providers.store`
and the Redis backends from `roomkit_providers.delivery`, `roomkit_providers.realtime`,
`roomkit_providers.orchestration` or `roomkit_providers.turns`. These providers
manage their own connections. Give them a DSN or a URL. They reject an existing
Python pool or client to prevent silently opening another connection.

If your application already shares an asyncpg pool or a redis.asyncio client,
keep the deprecated SDK imports and install `roomkit[postgres]` or `roomkit[redis]`.
Starting with this migration, those imports load compatibility code from
`roomkit-providers>=0.30.0`. Keep the SDK and provider up to date together.
The SDK imports issue a FutureWarning. Close the backend before closing the
shared client. The Redis turn backend still needs its URL for the heartbeat
and inbox connections that it owns.

## Terminal consoles

Install the extra with `python -m pip install "roomkit-providers[console]>=0.29.0"`.
Open the dashboard inside the application's event loop and close it before
the kit so the terminal and the original logging handlers are restored.

```python
from roomkit_providers.console import RoomKitConsole

async def run_with_dashboard(kit, run_call):
    dashboard = RoomKitConsole(kit)
    try:
        await run_call()
    finally:
        await dashboard.stop()
```

Use `terminal_input` and `terminal_select` from the same module in commands
that need a reply. They borrow the active prompt and fall back to standard
input in a pipe. For example, `await terminal_select([("y", "Allow"), ("n", "Deny")])`
returns `"y"`, `"n"` or `None` on cancellation.

Keep importing `CLIChannel` and `DiscussionConsole` from `roomkit`.
The updated SDK forwards `markdown=True` and `console=True` to these renderers.
RoomKit 0.123.0 still uses its bundled CLI renderer. Upgrade the SDK and
provider together to share one prompt. Classic mode needs neither Rich nor
prompt_toolkit.

## Conferences and event sources

Since 0.28.0, install `roomkit-providers[livekit]` and set `LIVEKIT_URL`,
`LIVEKIT_API_KEY` and `LIVEKIT_API_SECRET` on the server. Explicit settings
in `LiveKitConfig` take precedence. RoomKit still supplies the conference
channel, grants and mock backend.

```python
from roomkit_providers.conference import LiveKitConferenceBackend, LiveKitConfig

backend = LiveKitConferenceBackend(LiveKitConfig(audio_sample_rate=48_000))
```

Keep the backend open for the life of the conference and call
`await backend.close()` at shutdown. The Python adapter uses LiveKit's
Python SDK. Rust applications continue to use `roomkit-providers-livekit`.

SSE is included. Install `roomkit-providers[websocket]` for WebSocket input.
Pass the channel ID that should receive the messages.

```python
from roomkit_providers.sources import SSESource, WebSocketSource

events = SSESource("https://example.org/events", "chat", reconnect=True)
messages = WebSocketSource("wss://example.org/messages", "chat")
```

Both adapters accept JSON objects with `sender_id` and `text`. Use `parser=`
for a custom format. The default parsers are available as `default_json_parser`
in `roomkit_providers.sources.sse` and `roomkit_providers.sources.websocket`.
For SSE, supply `last_event_id=` to resume from a saved event ID. When
`reconnect=True`, the source remembers the ID across connections.
Use `rate_limit=` to limit deliveries and `max_reconnect_backoff=` to cap
the delay between retries.

## Voice transports

Use the optional Python adapters in `roomkit_providers.voice` with RoomKit's
voice and audio/video channels. Install only the extras your application needs.

| Transport | Install with pip | Import from `roomkit_providers.voice` |
| --- | --- | --- |
| Realtime PCM16 over WebSocket | `roomkit-providers[websocket]` | `WebSocketRealtimeTransport` |
| WebRTC voice | `roomkit-providers[fastrtc]` | `FastRTCVoiceBackend`, `mount_fastrtc_voice` |
| WebRTC audio and video | `roomkit-providers[fastrtc]` | `FastRTCVideoBackend`, `mount_fastrtc_av` |
| WebRTC speech to speech | `roomkit-providers[fastrtc]` | `FastRTCRealtimeTransport`, `mount_fastrtc_realtime` |
| SIP calls | `roomkit-providers[sip]` | `SIPVoiceBackend`, `SIPVideoBackend`, `SIPRealtimeTransport` |
| RTP packets | `roomkit-providers[rtp]` | `RTPVoiceBackend`, `RTPVideoBackend` |
| Twilio Media Streams | `roomkit-providers` | `TwilioWebSocketBackend` |
| WebTransport over HTTP/3 | `roomkit-providers[webtransport]` | `WebTransportBackend`, `WebTransportConnectRequest` |
| Buzz huddles | `roomkit-providers[buzz]` | `BuzzHuddleBackend`, `BuzzHuddleWatcher` |

```python
from roomkit_providers.voice import SIPRealtimeTransport, SIPVoiceBackend

phone = SIPVoiceBackend(local_sip_addr=("127.0.0.1", 5060), local_rtp_ip="127.0.0.1")
transport = SIPRealtimeTransport(phone)
```

Use `SIPVideoBackend` or `RTPVideoBackend` for a call with video. Each
includes the audio backend and shares its connection and call lifetime.
For Twilio, bind the WebSocket accepted by your server. The adapter handles
8 kHz mu-law media and leaves HTTP routing and authentication to the server.
The Buzz watcher subscribes through the native Buzz relay. It uses
`buzzkit` for audio only.

### Check a SIP call locally

`SIPVoiceBackend` handles signaling with `aiosipua` and sends media with
`aiortp`. Wrap it in `SIPRealtimeTransport` for a realtime voice channel.
Use `SIPVideoBackend` to receive a call with audio and video. Reserve at
least two even RTP ports for each such call and leave the adjacent ports
available for RTCP. For a gateway that negotiates media elsewhere, use
`RTPVoiceBackend` or `RTPVideoBackend` directly.

Both combined backends use the Rust transport in the installed wheel.
Keep the existing imports and constructors. No extra process is needed.
Use the `sip` extra when a Python invite filter needs an `aiosipua.IncomingCall`.
The hook receives a parsed request without authorization headers and no
socket. Return `None` to accept or a pair such as `(486, "Busy Here")`
to decline. Synchronous and asynchronous filters run on the application
event loop after authentication, before allocating media ports. Another
call can proceed during an asynchronous check. An invalid decision,
exception or timeout rejects the invitation.

```python
from roomkit_providers.voice import SIPVideoBackend

phone = SIPVideoBackend(
    local_sip_addr=("192.0.2.10", 5060),
    trusted_peers=[("192.0.2.12", 5060)],
    trusted_media_ips=["192.0.2.20"],
    playout=True,
    playout_max_delay_ms=200,
)

async def route(call):
    if call.invite.get_header("X-Room-ID") is None:
        return 403, "Room required"
    return None

phone.set_invite_filter(route)
```

Use `set_auth_resolver` for a synchronous password lookup by username.
A missing password falls back to `auth_users`. A resolver exception
rejects the invitation. Keep blocking work off the event loop.
The normal `dial` method originates audio calls. An incoming offer
without a compatible video codec can still establish audio.

Subscribe to `phone.on_session_ready` for every call and
`phone.video.on_session_ready` for its negotiated track. Both share a
session ID. Disconnecting either ends the call. The corresponding
`on_client_disconnected` callbacks run once, including on local hangup.
Protocol observers receive SIP call summaries without raw packets.
A remote Q.850 Reason is available in `session.metadata["bye_reason"]`.

The combined backends include G.722. For the Python voice-only backends,
install the optional codec with `python -m pip install G722`.
Use `codec=9` when dialing with SIP. For standalone RTP, pass
`payload_type=9` and keep `clock_rate=8000`. Provide 16 kHz mono PCM16
in both cases. A 20 ms frame holds 320 samples and advances the RTP clock
by 160 ticks. The standalone backend rejects any other clock for payload 9.

A SIP deployment can restrict which endpoints exchange signaling and where
SDP can direct audio or video. For example, this phone accepts SIP from one
PBX and allows that PBX to send media through a separate relay.

```python
from roomkit_providers.voice import SIPVoiceBackend

phone = SIPVoiceBackend(
    local_sip_addr=("192.0.2.10", 5060),
    trusted_peers=[("192.0.2.12", 5060)],
    trusted_media_ips=["192.0.2.20"],
)
```

Use literal IP addresses. The peer list matches both the IP and UDP port,
including for dialing and registration. An empty peer list blocks all SIP
peers. Omitting the list leaves signaling unrestricted. With either list
configured, SDP destinations must match the signaling IP or an additional
relay IP. Use `trusted_media_ips=[]` to allow only the signaling IP.
The voice-only Python backend retains its prior routing when both lists
are absent. The **combined SIP backend always checks both media destinations**,
including on an in-dialog INVITE. Even if both lists are absent, only the
signaling peer's IP is accepted. List additional media relays explicitly in
`trusted_media_ips`. `SIPVideoBackend(symmetric_rtp=True)` raises `ValueError`
at construction because an incoming packet cannot authorize a new destination.

Configure `auth_users` or the
authentication callback separately to challenge incoming SIP requests.
Digest leaves the audio unencrypted. The SDP checks restrict negotiated
destinations and do not authenticate received RTP packets.

For a PBX behind a router, set `advertised_ip` to the address the PBX can
reach. It replaces the IP in SIP Via, Contact and SDP. It does not bind
that address or remap ports. Forward the SIP port and the configured
RTP/RTCP range if needed. Always await `phone.close()` so the phone can
answer an authentication challenge when removing its registration.

For the Python voice-only backend, use an explicit nonzero SIP port with the published `aiosipua` 0.7.1 wheel.
When asked for a dynamic port, that build sends zero in Contact. To use
`local_sip_addr=("127.0.0.1", 0)`, build the revision below with Rust
in the environment where you installed the SIP extra.

```sh
python -m pip install --force-reinstall --no-deps 'aiosipua @ git+https://github.com/anganyAI/aiosipua@e5efbb9e7fd136d8c049edf6db5236fc3ab0fc94'
```

From a checkout with the matching Python package installed, run the loopback
tests without a phone number, microphone, camera or external SIP service.

```sh
python -m pip install 'roomkit-providers[sip]' pytest pytest-asyncio
python -I -m pytest -q tests/python/voice/test_sip_loopback.py
```

The tests check an authenticated call with bidirectional PCMU audio, repeated
DTMF digits with and without SIP, and an incoming video call carrying a
synthetic H.264 packet. They check advertised addresses, authenticated
unregistration and removal of both tracks on remote hangup.
The video test checks packet delivery. It does not decode images.

### Check Python calls against Rust

The `aiortp` 0.8.0 wheel on PyPI reverses A-law sample polarity. A pair of
Python phones using that wheel can reproduce the original audio because
both ends reverse the sign. The PCMA check against Rust catches this.
For PCMA, install the corrected source revision used in the Rust workspace.
Its version number is unchanged, so force a reinstall in your test environment.
This build requires Rust. PCMU works with the released wheel.

```sh
python -m pip install --force-reinstall --no-deps 'aiortp @ git+https://github.com/anganyAI/aiortp@e1fbfcab24ac07a263bab38abc046b09d9561730'
ROOMKIT_PYTHON="$(python -c 'import sys; print(sys.executable)')" cargo test --locked -p roomkit-providers-rtp --features sip --test python_interop
```

The probe calls both Python backends in each direction with PCMU, PCMA
and G.722, with and without Digest authentication. The combined backend
includes G.722. Install the optional Python codec with
`python -m pip install G722` for the four wideband voice-only cases.
Each of the 24 audio calls checks PCM rate, audio polarity, repeated
keypad events and hangup. Two further cases send a fragmented H.264
picture from Python to Rust and compare the returned data, timestamp
and keyframe flag over standalone RTP and SIP.

### Browser calls

Install `python -m pip install "roomkit-providers[fastrtc]>=0.19.0"`. The
extra includes the headless FastRTC transport and its FastAPI dependencies.
It does not install Gradio. Keep your channel, session factory and
authentication callback when switching imports.

```python
from roomkit_providers.voice import FastRTCVoiceBackend, mount_fastrtc_voice

backend = FastRTCVoiceBackend()
mount_fastrtc_voice(app, backend, path="/voice", auth=authenticate)
```

For a shared microphone and camera connection, use `FastRTCVideoBackend`
and `mount_fastrtc_av`. For a speech-to-speech model that detects its own
turns, use `FastRTCRealtimeTransport` and `mount_fastrtc_realtime`.
Applications that define their own stream handlers can import `Stream`,
`AsyncStreamHandler` and `current_context` from `roomkit_providers.webrtc`.

## Local microphone and speakers

Install the optional device driver on the machine that owns the microphone.
On Linux, install the PortAudio runtime from your distribution as well.

```bash
python -m pip install "roomkit-providers[local-audio]>=0.16.0"
```

```python
from roomkit_providers.local_audio import LocalAudioBackend, LocalMicSource

# A single session can let the backend open its own microphone.
backend = LocalAudioBackend(input_device=0, output_device=0)
```

For a wake listener and a voice session on the same microphone, start one
source. Record a mark at the start of speech and use it to replay the start
of the request to the session.

```python
async def listen_until_done(on_frame, done):
    source = LocalMicSource(backlog_seconds=10)
    backend = LocalAudioBackend(source=source)
    backend.on_audio_received(on_frame)
    source.start()
    try:
        mark = source.mark()
        # The wake listener can now decide whether to open the session.
        session = await backend.connect(
            "room", "listener", "voice", metadata={"capture_since": mark}
        )
        await backend.start_listening(session)
        await done.wait()
    finally:
        await backend.close()
        source.stop()
```

Pass an echo canceller with `aec=` to use the played audio as a reference.
An application that starts a shared source also stops it after its last
subscriber leaves. Closing a session only detaches its own subscription.

## Local model files

Use `roomkit_providers.local_models` wherever you previously imported
`roomkit.local_models`. The Python command and the Rust
[`roomkit-local-models` command](../crates/roomkit-providers-local-models/README.md)
share one catalogue and reuse completed downloads. Keep your existing
`ROOMKIT_MODELS_DIR`. When unset, the default is `$XDG_CACHE_HOME/roomkit/models`
or `~/.cache/roomkit/models`.

```sh
python -m roomkit_providers.local_models list --kind sherpa-onnx-vad
python -m roomkit_providers.local_models download ten-vad
python -m roomkit_providers.local_models path ten-vad
```

Only the download step needs a network connection. The Rust installer checks
each file against its pinned SHA-256 before publishing the cache entry.
`list` marks completed downloads with `*` and changed file pins with `!`.
Repeat `download` to update an outdated entry.

```python
from roomkit_providers.local_models import is_downloaded
from roomkit_providers.pipeline.vad.sherpa_onnx import SherpaOnnxVADConfig

if is_downloaded("ten-vad"):
    settings = SherpaOnnxVADConfig.from_local_model("ten-vad")
```

A missing or outdated entry raises `ModelNotDownloadedError` when the
configuration is built. The exception includes the setup command. The
blocking `download_local_model` helper also accepts a custom `LocalModel`
with its own pins. Python handles custom downloads, including ZIP and XZ
archives. A custom entry with a catalogue name and different pins uses
the caller's pins.

## Audio pipeline

Install the extras for the stages you run. The optional adapters use their
Python or system libraries. WebRTC AGC2 runs in Rust through Sonora and
requires no extra. For example, combine adaptive gain with TEN-VAD.

```bash
python -m pip install "roomkit-providers[sherpa-pipeline]"
python -m roomkit_providers.local_models download ten-vad
```

```python
from roomkit.voice.pipeline import AudioPipelineConfig
from roomkit_providers.pipeline.agc import WebRTCAGCProvider
from roomkit_providers.pipeline.vad import SherpaOnnxVADConfig, SherpaOnnxVADProvider

pipeline = AudioPipelineConfig(
    agc=WebRTCAGCProvider(),
    vad=SherpaOnnxVADProvider(SherpaOnnxVADConfig.from_local_model("ten-vad")),
)
```

| Stage | Import from | Optional dependency |
| --- | --- | --- |
| `WebRTCAGCProvider` | `roomkit_providers.pipeline.agc` | Included in the wheel |
| `WebRTCAECProvider` | `roomkit_providers.pipeline.aec` | `webrtc-aec` |
| `SpeexAECProvider` | `roomkit_providers.pipeline.aec` | System `libspeexdsp` |
| `WebRTCNoiseSuppressorProvider` | `roomkit_providers.pipeline.denoiser` | `webrtc-aec` |
| `RNNoiseDenoiserProvider` | `roomkit_providers.pipeline.denoiser` | System `librnnoise` or `rnnoise` |
| `AICousticsDenoiserProvider` | `roomkit_providers.pipeline.denoiser` | `aicoustics` |
| `SherpaOnnxDenoiserProvider` | `roomkit_providers.pipeline.denoiser` | `sherpa-pipeline` |
| `SherpaOnnxVADProvider` | `roomkit_providers.pipeline.vad` | `sherpa-pipeline` |
| `SherpaOnnxDiarizationProvider` | `roomkit_providers.pipeline.diarization` | `sherpa-pipeline` |
| `SherpaOnnxWakeWordDetector` | `roomkit_providers.pipeline.wake` | `sherpa-pipeline` |
| `TinyAsrWakeWordDetector` | `roomkit_providers.pipeline.wake` | Included in the wheel |
| `SmartTurnDetector` | `roomkit_providers.pipeline.turn` | `smart-turn` |

Import each configuration from the same module as its provider.
The `sherpa-pipeline` extra installs both Sherpa Python and its matching
2.0.4 runtime. For native STT or TTS alone, use `sherpa-onnx`.

For speaker identification, pass a Sherpa speaker embedding model to
`SherpaOnnxDiarizationConfig(model=...)`. Use `extract_embedding(pcm, 16000)`
on a sample from each speaker, then `enroll_speaker(name, embedding)`.
Configure the provider as the pipeline's `diarization` stage alongside a VAD.
Use 16 kHz mono PCM16. Each stream has its own speech buffer. Enrollments
are shared across streams on that provider, so use one instance per room.
An unmatched voice returns `speaker_id=None`.

For a French wake phrase, install the
[noncommercial Kroko model](../crates/roomkit-providers-sherpa-onnx/README.md#wake-phrases)
with `python -m roomkit_providers.local_models download zipformer-fr-kroko-2025-08-06`.
Pass `SherpaOnnxWakeWordDetector.kroko_fr(["hey nova"])` to the SDK's
`WakeWordListener`. The detector accepts mono or stereo PCM16. Call
`reset(stream)` before changing the input rate of a stream.

`TinyAsrWakeWordDetector` listens the same way on weights that allow commercial
use. Download them with `python -m roomkit_providers.local_models download tinyasr-fr-de`,
then pass `TinyAsrWakeWordDetector.french(["hey nova"])` to the listener. The [TinyASR guide](../crates/roomkit-providers-tinyasr/README.md#compared-with-kroko)
compares the two detectors.

The gain stage accepts aligned mono or stereo PCM16 at 8, 16, 32, 44.1
or 48 kHz. If you process frames directly, pass the same stream identifier
to `process(frame, stream)` throughout a call and `reset(stream)` on hangup.
Use `close()` once all streams have ended. Keep gain disabled in the echo
canceller when using a separate controller.

## Tracing and profiling

Install the extras you use with
`pip install 'roomkit-providers[opentelemetry,pyroscope]'`.
The old SDK names were `roomkit.telemetry.OpenTelemetryProvider` and
`roomkit.telemetry.PyroscopeProfiler`. The constructors have the same
keywords under `roomkit_providers.telemetry`.

```python
from opentelemetry.sdk.trace import TracerProvider
from opentelemetry.sdk.trace.export import ConsoleSpanExporter, SimpleSpanProcessor

from roomkit import RoomKit
from roomkit.telemetry import SpanKind
from roomkit_providers.telemetry import OpenTelemetryProvider

tracer = TracerProvider()
tracer.add_span_processor(SimpleSpanProcessor(ConsoleSpanExporter()))
telemetry = OpenTelemetryProvider(tracer_provider=tracer)

async def run():
    async with RoomKit(telemetry=telemetry):
        span = telemetry.start_span(SpanKind.CUSTOM, "example")
        telemetry.end_span(span)
```

Call `await run()` from your application. The provider uses the host
OpenTelemetry tracer, meter and propagators. You can also pass
`meter_provider=`. Without explicit providers it uses the application
globals. Session flushes run on a worker. Closing ends active spans and
waits up to `shutdown_flush_timeout` seconds for the final explicit
tracer flush. The application owns the exporters and their shutdown.

```python
from roomkit_providers.telemetry import PyroscopeProfiler

profiler = PyroscopeProfiler(application_name="voice")
profiler.start()
try:
    with profiler.tag_session(room_id="support", backend="local"):
        total = sum(i * i for i in range(1_000_000))
finally:
    profiler.stop()
```

Pyroscope samples Python stacks using `pyroscope-io` and sends profiles to
`http://localhost:4040` by default. Start once per process. Short or idle
scopes may contain no samples. Only attach labels suitable for the collector.
Use `tag(**labels)` for custom labels. If the installed sampler lacks
`detect_subprocesses`, requesting it logs a warning.

## Audio telemetry

`AudioTelemetry` accepts decoded frames from any backend and sends them to an
HTTP receiver, such as the **Monitor** tab of
[Audio Telemetry Engine](https://github.com/karmishhh/audio-telemetry-engine/blob/main/docs/api.md#monitor-external-audio-over-http).
To observe both sides of a voice channel,
register taps once on the channel, then enable individual sessions explicitly.

```python
from roomkit_providers.audio_telemetry import AudioTelemetry

endpoint = "http://127.0.0.1:8000/v1/ingest"
tracks = {}

def inbound(session, frame):
    pair = tracks.get(session.id)
    if pair and pair[0] is session:
        pair[1].push_frame(frame)

def outbound(session, data, rate):
    pair = tracks.get(session.id)
    if pair and pair[0] is session:
        pair[2].push_pcm(data, rate)

channel.add_media_tap(inbound)
channel.add_outbound_media_tap(outbound)

# After authorization, with the actual rates delivered by these taps.
tracks[session.id] = (
    session,
    AudioTelemetry(endpoint, "demo", "inbound", 16000),
    AudioTelemetry(endpoint, "demo", "reply", 24000),
)
```

When capture ends, remove the entry first. Await both closes outside the
callback and handle any `ProviderError` separately from the call.

```python
import asyncio

_, incoming, reply = tracks.pop(session.id)
await asyncio.gather(incoming.close(), reply.close())
```

A channel tap sees processed incoming audio and synthesized outgoing audio.
For a conference or custom pipeline, call `push_frame(frame)` directly at the
chosen stage. For raw mono little-endian PCM16, call `push_pcm(data, rate)`.
A false return means that telemetry track stopped. The call can continue.
Use a separate track per source and direction, and a new offset after a gap.

The receiver gets the audio. Use opaque labels, an authorized destination
and HTTPS outside a trusted local setup. See the [wire format and limits](../crates/roomkit-providers-audio-telemetry/README.md#wire-and-lifecycle)
for stereo mixing, sample rates, backpressure and shutdown.

## Chat model discovery

Call the class method for an offline snapshot. It needs no account, API key
or network access. Each call returns a fresh list. The image clients have
the same method.

```python
from roomkit_providers.image.openai import OpenAIImage
from roomkit_providers.llm.openai import OpenAI
from roomkit_providers.llm.polargrid import PolarGrid

chat_ids = [model.id for model in OpenAI.available_models()]
image_ids = [model.id for model in OpenAIImage.available_models()]
edges = PolarGrid.available_regions()
```

Use `await provider.list_models()` to populate a model picker for the current
account. It keeps the server's model order and fills missing details from
the local catalogue by exact ID. A positive live context limit or an explicit
`supports_vision=False` takes precedence. Unknown models stay usable by ID.
Missing metadata means unknown. An empty capabilities list makes no promise
about tool support.

`ProviderClass.available_models()` and `provider.catalog_entry()` work offline.
A successful lookup never changes the catalogue shared by other accounts.
A failed request still raises an error. Providers without a listing API
continue to use their own catalogue.

- Mistral and Anthropic report input limits and image support. Mistral also
  reports tool support when available.
- OpenAI-compatible servers can supply a name, context length and input
  modalities. OpenRouter also advertises supported request parameters.
- Gemini keeps its generation filter and uses input limits and thinking
  support. Ollama reads the model architecture's context length and vision
  support from the existing `/api/show` response. The running server may
  allocate a smaller context.

## Amazon Ergo on Vercel and Bedrock

Choose one route per request. Both providers implement RoomKit's `AIProvider`
with Chat Completions, including streaming, tool calls and structured output.
The application supplies its credentials. A Vercel AI Gateway key is sufficient
for the Vercel route. Direct access requires a Bedrock API key and a source
region enabled for the chosen inference profile.

```python
import asyncio
import os

from roomkit.providers.ai import AIContext, AIMessage
from roomkit_providers.llm.bedrock import Bedrock, BedrockConfig
from roomkit_providers.llm.vercel import Vercel, VercelConfig


async def ask(*, direct: bool = False):
    if direct:
        provider = Bedrock(BedrockConfig(
            api_key=os.environ["AWS_BEARER_TOKEN_BEDROCK"],
            region="us-west-2",
            model="global.amazon.ergo-1.0",
        ))
    else:
        provider = Vercel(VercelConfig(
            api_key=os.environ["AI_GATEWAY_API_KEY"],
            model="amazon/ergo-1.0",
            only=["bedrock"],
        ))

    try:
        turn = AIContext(messages=[AIMessage(role="user", content="Explain a solar eclipse.")])
        async for text in provider.generate_stream(turn):
            print(text, end="", flush=True)
    finally:
        await provider.close()


asyncio.run(ask())  # Use ask(direct=True) for Bedrock Runtime.
```

On [Vercel AI Gateway](https://vercel.com/docs/ai-gateway/models-and-providers/provider-options),
`only=["bedrock"]` prevents failover to other providers. Use `order=["bedrock"]`
alone to prefer Bedrock and allow alternatives. Other gateway settings go
under `extra_body={"providerOptions": {"gateway": {...}}}`. Set each routing
option in just one place. `list_models()` queries the gateway's language
model catalogue independently of those routing preferences.

On [Bedrock Runtime](https://docs.aws.amazon.com/bedrock/latest/userguide/inference-chat-completions.html),
`region` selects the API endpoint. The inference profile determines where
processing may occur. `global.amazon.ergo-1.0` allows worldwide routing and
`us.amazon.ergo-1.0` limits inference to US regions. The Runtime endpoint has
no OpenAI-compatible model list, so `list_models()` returns the two bundled
profiles offline. Other compatible models can be supplied by ID. This
catalogue does not check your account's permissions.

[Ergo](https://docs.aws.amazon.com/bedrock/latest/userguide/model-card-amazon-ergo-1-0.html)
uses part of the completion budget for reasoning. Both providers default to
8192 completion tokens for Ergo and omit temperature. Set `max_tokens` to
override the budget or `None` to omit it. Ergo always reasons, so a request
to disable reasoning sends its lowest accepted effort, `low`.

An async `token_source` can supply fresh bearer tokens for either provider
in place of `api_key`. Direct Bedrock access uses bearer authentication.
AWS access key pairs and SigV4 signing are outside this adapter's scope.

## Mistral 5

Use `mistral-5-nano` or `mistral-5-flash`. The versioned IDs
`mistral-5-0-nano` and `mistral-5-0-flash` select the same catalogue
entries. The request preserves the exact ID you supplied.

```python
import os

from roomkit_providers.llm.mistral import Mistral, MistralConfig


async def list_mistral_models():
    provider = Mistral(MistralConfig(
        api_key=os.environ["MISTRAL_API_KEY"],
        model="mistral-5-nano",
        reasoning_effort="low",
    ))
    try:
        return await provider.list_models()
    finally:
        await provider.close()
```

Both [preview models](https://docs.mistral.ai/resources/release-notes/2026-12-17-mistral-5-nano-and-flash-public-preview)
accept images and support tools and structured outputs. The published
[Nano](https://huggingface.co/mistralai/NemoChonk-Nano-95B-A7B-Preview)
and [Flash](https://huggingface.co/mistralai/NemoChonk-Flash-422B-A24B-Preview)
model cards specify `low`, `high` and `max` reasoning effort.
RoomKit maps `none`, `minimal` and `medium` to `low`, and `xhigh` to `high`
on these models. Omit the effort to use the model default.

## Apple Vision OCR

On macOS, install the Xcode command line tools for `xcrun swift`. Apple Vision
recognizes text locally. Pass a RoomKit `VideoFrame` with codec `raw_rgb24`
and three packed bytes per pixel. Reuse one provider across selected frames.

```python
from roomkit_providers.vision.apple import AppleVisionOCR


async def read_frames(frames):
    ocr = AppleVisionOCR()
    try:
        await ocr.warmup()
        async for frame in frames:
            result = await ocr.analyze_frame(frame)
            print(result.text, result.metadata["blocks"])
    finally:
        await ocr.close()
```

Each block includes `text`, `confidence` and `rect` as
`[x, y, width, height]` in pixels from the top-left corner.
`result.metadata["sequence"]` identifies the input frame.

## Amazon Nova 2.5 Sonic

Use `NovaSonicProvider` with a RoomKit realtime transport. This example uses
the French voice `ambre` and mono PCM16, with 16 kHz input and 24 kHz output.
The application supplies the server's AWS credentials, including
`AWS_SESSION_TOKEN` for temporary credentials. The IAM principal needs
[`bedrock:InvokeModel`](https://docs.aws.amazon.com/bedrock/latest/APIReference/API_runtime_InvokeModelWithBidirectionalStream.html)
for `amazon.nova-2-5-sonic`. The [Bedrock API key](https://docs.aws.amazon.com/bedrock/latest/userguide/api-keys-reference.html)
used for Ergo chat cannot authorize this operation.

```python
import os
from roomkit import RealtimeVoiceChannel
from roomkit_providers.realtime.bedrock import NovaSonicConfig, NovaSonicProvider


def voice_channel(transport):
    config = NovaSonicConfig(
        access_key_id=os.environ["AWS_ACCESS_KEY_ID"],
        secret_access_key=os.environ["AWS_SECRET_ACCESS_KEY"],
        session_token=os.getenv("AWS_SESSION_TOKEN"),
        region="us-east-1",
    )
    return RealtimeVoiceChannel(
        "voice",
        provider=NovaSonicProvider(config),
        transport=transport,
        voice="ambre",
        system_prompt="Réponds en français.",
        input_sample_rate=16000,
        output_sample_rate=24000,
    )
```

The provider sends silence during microphone pauses and keeps listening for
interruptions. End the session when the caller hangs up. A single Bedrock
stream lasts up to eight minutes. See the [Sonic guide](../crates/roomkit-providers-bedrock/README.md)
for voices, function tools and session limits.

## Muse Realtime Voice

Set `META_API_KEY` in the server environment. This example takes a RoomKit
transport and uses the French voice `cedar`. The model expects 24 kHz mono
PCM16 in both directions. Close the session promptly because connected time
is billable even during pauses.

```python
import os
from roomkit import RealtimeVoiceChannel
from roomkit_providers.realtime.meta import MetaRealtimeConfig, MetaRealtimeProvider


def voice_channel(transport):
    config = MetaRealtimeConfig(api_key=os.environ["META_API_KEY"])
    return RealtimeVoiceChannel(
        "voice",
        provider=MetaRealtimeProvider(config),
        transport=transport,
        input_sample_rate=24000,
        output_sample_rate=24000,
        voice="cedar",
    )
```

Run the [microphone demo](https://github.com/roomkit-live/roomkit-examples/blob/main/python/realtime/providers/meta_realtime.py) from the repository root
and ask when the Montreal shop closes. Both modes use the same local tool.

```sh
uv run --with 'roomkit[local-audio,webrtc-aec]' python ../roomkit-examples/python/realtime/providers/meta_realtime.py
uv run --with 'roomkit[local-audio,webrtc-aec]' python ../roomkit-examples/python/realtime/providers/meta_realtime.py --hosted
```

The first command uses `delegation="CLIENT"` with a RoomKit
`AIProviderReasoningBackend`. Substitute any RoomKit AI provider there.
The second uses `delegation="RESPONSES"` for hosted reasoning. Both examples
need access to Muse Ember and end after two minutes or on Ctrl+C. See
[the Meta provider guide](../crates/roomkit-providers-meta/README.md#reasoning-and-tools)
for session settings and tool behavior.

WebRTC AEC3 uses the speaker output to cancel echo while keeping the microphone
open for interruptions. If Muse still hears itself, add `--half-duplex` to mute
the microphone during playback. The demo also uses this mode when the optional
echo canceller is unavailable.

## OpenAI Realtime and GPT-Live

Install `roomkit-providers>=0.21.0`. The native clients open the speech
connection when a session starts. Pass the API key to a configuration
object and the configuration to the provider.

```python
import os

from roomkit import RealtimeVoiceChannel
from roomkit_providers.realtime.openai import OpenAIRealtimeConfig, OpenAIRealtimeProvider


def voice_channel(transport):
    config = OpenAIRealtimeConfig(api_key=os.environ["OPENAI_API_KEY"])
    return RealtimeVoiceChannel(
        "voice",
        transport=transport,
        provider=OpenAIRealtimeProvider(config),
        input_sample_rate=24000,
        output_sample_rate=24000,
    )
```

The default model is `gpt-realtime-2.1`. Send PCM16 at 24 kHz. For an 8 kHz
telephony stream, supply G.711 bytes in the selected codec (`pcmu` by
default or `pcma`). Set `language`, `turn_detection_type`, `image_detail`
or `reasoning_effort` in the session's `provider_config`. A response can
call several tools. The provider requests one continuation after all
the tools have replied and the original response has ended.

For full-duplex speech, select the reasoning backend for GPT-Live.

```python
import os

from roomkit_providers.realtime.openai_live import (
    HostedReasoning,
    OpenAILiveConfig,
    OpenAILiveProvider,
)

config = OpenAILiveConfig(
    api_key=os.environ["OPENAI_API_KEY"],
    model="gpt-live-1.2",
    delegation=HostedReasoning(model=os.environ["BACKEND_MODEL"]),
)
provider = OpenAILiveProvider(config)
```

Omit `delegation` to answer delegation events in your application.
The [microphone example](https://github.com/roomkit-live/roomkit-examples/blob/main/python/realtime/realtime_voice_local_openai_live_backend.py)
keeps the call open during the lookup. For a caller-owned WebRTC peer,
install RoomKit 0.126.0 or newer. Authorize the caller and requested media
before passing a `WebRTCOffer` to `await provider.negotiate_webrtc(offer)`.
The caller exchanges media directly with the service.

## Browser video

Install `roomkit-providers[websocket-video]>=0.27.0` for FastAPI and use a
WebSocket-capable ASGI server. Mount the video route once per application.
Use a session factory to associate each connection with its RoomKit room.

```python
from fastapi import FastAPI
from roomkit_providers.video import WebSocketVideoBackend, mount_websocket_video

app = FastAPI()
backend = WebSocketVideoBackend(default_codec="raw_rgb24")
mount_websocket_video(app, backend, path="/video/ws")
```

The browser sends JSON configuration with `type="config"`, `width`, `height`
and `codec`. Each binary video message starts with a flags byte and a
big-endian unsigned 32-bit sequence number. Bit 0 marks keyframes and
bits 1–3 select H.264 (0), VP8 (1) or RGB24 (2). This transport has its
own framing. Use the avatar protocol below for audio-driven animation.

## Video avatars

Version 0.27.0 moves two Python adapters to `roomkit_providers.video`.
Both implement the SDK's `AvatarProvider`. They return a list of RGB24
frames from `feed_audio` and `flush`. These operations are synchronous.
When calling them directly from an async application, run them on a worker
thread. Give each server session its own avatar instance.

### Remote animation

Install `roomkit-providers[websocket-avatar]>=0.27.0`. The server receives
the reference portrait and audio. Use a trusted endpoint with HTTPS outside
loopback.

```python
import asyncio
from roomkit_providers.video import WebSocketAvatarProvider

async def animate(portrait: bytes, pcm: bytes):
    avatar = WebSocketAvatarProvider("http://127.0.0.1:8765", sample_rate=16000)
    await avatar.start(portrait, width=512, height=512)
    try:
        frames = await asyncio.to_thread(avatar.feed_audio, pcm, 16000)
        frames.extend(await asyncio.to_thread(avatar.flush))
        return frames
    finally:
        await avatar.stop()
```

Paths are relative to the base URL. The server accepts a JSON `POST /start`
with a base64 `reference_image`, `width`, `height` and `sample_rate`.
It may return `fps` in the JSON response. Send signed little-endian mono
PCM16 at the configured rate to `/ws/stream`. Each binary reply starts with
unsigned 16-bit big-endian width and height followed by packed RGB24 pixels.
An empty reply ends the batch. Send empty bytes to flush. `GET /idle_frame`
returns one such frame. `POST /stop` ends the session.

### Local animation

Install `roomkit-providers[musetalk]>=0.27.0` for OpenCV and Pillow.
Separately install a trusted MuseTalk v1.5 checkout, its inference
dependencies and CUDA-enabled PyTorch. Use the checkout's model layout
with `models/musetalkV15`, `models/sd-vae`, `models/whisper` and
`models/face-parse-bisent/79999_iter.pth`. The parser reads the ResNet
weights already present in that checkpoint. The adapter never disables
PyTorch's weights-only loading policy. Use one checkout per process.

```python
from roomkit_providers.video import MuseTalkAvatarProvider

avatar = MuseTalkAvatarProvider("/path/to/MuseTalk", fps=30, device="cuda")
```

Use the same lifecycle as the remote adapter. Send a PNG or JPEG portrait
and mono PCM16 audio. The adapter resamples to 16 kHz for Whisper. Call
`flush()` at the end of each turn. With OpenCV 4 and the bundled Haar
cascade it locates the face automatically. If no face is found or the
cascade is unavailable, including on OpenCV 5, it uses a center crop and
logs a warning. Center the face in the portrait or install an OpenCV 4
build with Haar support.

## Video filters and subtitles

These Python adapters are available from `roomkit_providers.video` in
0.26.0. Install the extras for the stages your application constructs.

| Extra | Stages |
| --- | --- |
| `local-video` | `VideoEffectTransform`, `WatermarkFilter`, `TextOverlayRenderer`, `ImageOverlayRenderer` and the default renderer for `subtitle_overlay` |
| `video-overlay` | `RichOverlayRenderer` for styled text and tables with Pillow |
| `mediapipe` | `FaceTouchFilter`, configured with `FaceTouchConfig`, `FaceTouchSensitivity` and `FaceZone` |
| `yolo` | `YOLODetectorFilter` for Ultralytics weights |

`CensorVideoFilter` needs only the base package. Place it after the detector
that supplies its labels. Each stage processes RGB24 frames.

```bash
python -m pip install "roomkit-providers[local-video,yolo]>=0.26.0"
```

```python
from roomkit.video.pipeline import VideoPipelineConfig
from roomkit_providers.video import CensorVideoFilter, WatermarkFilter, YOLODetectorFilter

pipeline = VideoPipelineConfig(filters=[
    YOLODetectorFilter(model="yolo26n.pt", classes={"person"}, every_n_frames=2),
    CensorVideoFilter(blocked_labels={"person"}),
    WatermarkFilter(text="Demo"),
])
```

YOLO reuses the last labels between inferences. A new category generates
one event. The category can generate another after a detection without it.
A bad box retains the label for censoring. Detection can miss people.
Do not rely on this pipeline alone to conceal sensitive information.

`YOLODetectorFilter` uses the Ultralytics interface. Use its native
weights or an Ultralytics-compatible export
with the appropriate inference runtime. The Rust ONNX detector reads two
outputs named `pred_boxes` and `logits`. Its example file cannot be passed
directly to the Python filter.

The detection engines can download model assets on first use. For offline
inference, supply local weights and set `face_model` and `hand_model` to
existing MediaPipe task files.

For subtitles, keep one filter per room. This example requires a RoomKit
SDK with the `room_id` option on `SubtitleManager`.

```python
from roomkit_providers.video import subtitle_overlay

captions = subtitle_overlay(kit, room_id="demo", max_lines=1)
pipeline = VideoPipelineConfig(filters=[captions])
```

For manual control, pass an `OverlayFilter` to the SDK's `SubtitleManager`.
A custom renderer can handle the text without loading OpenCV.

## Continuous video capture

Install only the extras needed for the devices you use.

```bash
python -m pip install "roomkit-providers[local-video,screen-capture]>=0.25.0"
```

```python
from roomkit_providers.video import LocalVideoBackend, ScreenCaptureBackend

camera = LocalVideoBackend(device=0, fps=15, width=640, height=480)
screen = ScreenCaptureBackend(monitor=1, fps=5, scale=0.75, diff_threshold=0.01)
```

Pass one backend to the RoomKit video channel. The webcam uses OpenCV.
The screen reader uses MSS and can limit the captured area with
`region=(left, top, width, height)` in place of a monitor. Frame callbacks
receive RGB24 bytes. Use `stop_capture(session)` and `start_capture(session)`
to pause and resume on the same timeline. A failed read ends the session.
Reconnect to get a new session after restoring the device.

Each backend coordinates disconnect callbacks with shutdown when the
SDK exposes `roomkit.video.VideoCallbackTasks`. On older SDKs a callback
may finish after the backend closes.

## Video codecs and recording

Install `roomkit-providers[video]>=0.24.0` for FFmpeg through PyAV, or
`roomkit-providers[local-video]>=0.24.0` for the OpenCV camera recorder.
Import the implementations from the same package. Both dependencies load
only when a stage needs them.

```python
from roomkit.video.pipeline import VideoPipelineConfig
from roomkit_providers.video import (
    PyAVVideoDecoder,
    PyAVVideoEncoder,
    PyAVVideoResizer,
)

incoming = VideoPipelineConfig(
    decoder=PyAVVideoDecoder(output_format="rgb24"),
    resizer=PyAVVideoResizer(width=640, height=480),
)
outgoing = PyAVVideoEncoder(fps=30)
```

Use `PyAVVideoRecorder` or `OpenCVVideoRecorder` with the SDK's
`VideoRecordingConfig` to record one camera. Use `PyAVMediaRecorder` with
`MediaRecordingConfig` and `RoomRecorderBinding` for synchronized room audio
and video. Configure an encryption provider or set
`storage_encrypted_at_rest=True` only when the destination encrypts the
recording. The latter flag declares a property of the storage system.
It does not encrypt files.

## Prism, PersonaPlex and Anam

Install `roomkit-providers>=0.23.0`. The Prism and PersonaPlex clients
share the Rust realtime session manager.

```python
import os
from roomkit_providers.realtime.rime import RimeRealtimeConfig, RimeRealtimeProvider
from roomkit_providers.realtime.personaplex import PersonaPlexConfig, PersonaPlexRealtimeProvider

prism = RimeRealtimeProvider(RimeRealtimeConfig(api_key=os.environ["RIME_API_KEY"]))
speech = PersonaPlexRealtimeProvider(PersonaPlexConfig(server_url=os.environ["PERSONAPLEX_URL"]))
```

Prism owns turn detection. Use 16 kHz input and 24 kHz output. Keep
`server_vad=True`. Typed turns wait for readiness. If an acknowledgement
is lost, the outcome is unknown. Avoid automatically replaying the turn.
Catch `roomkit.providers.ai.ProviderError` for rejected connection options,
live changes and tool results. Closing during setup fails the pending connection.
After disconnect, microphone writes on the old session are ignored, including
when another session reuses its ID.


PersonaPlex accepts 16 or 24 kHz input and delivers 24 kHz audio. Its native
Opus codec replaces the Python `sphn` dependency. Set the prompt and voice
at connection time. Use a trusted certificate for remote endpoints. A
plain WebSocket works on loopback. Avoid logging the URL with its prompt.

For Anam install `roomkit-providers[anam]>=0.23.0`. This optional Python
adapter uses the official SDK for WebRTC.
It forwards user speech boundaries, incremental captions and assembled final
messages. Use 48 kHz playback for WebRTC audio. The adapters work with Anam
0.12 and 0.17. New applications should install the current SDK. Daily and WHIP
egress use separate server-side flows outside this adapter.

```python
import os
from roomkit_providers.anam import AnamConfig, AnamRealtimeProvider

avatar = AnamRealtimeProvider(AnamConfig(
    api_key=os.environ["ANAM_API_KEY"], persona_id=os.environ["ANAM_PERSONA_ID"]
))
```

Use `AnamRealtimeProvider` on a realtime audio-video channel. To animate
existing speech, use `AnamAvatarProvider` with the audio-video bridge.

## Deepgram Voice Agent and ElevenLabs Agents

Install `roomkit-providers>=0.22.0`. The native clients handle the WebSocket
connection. Use a separate transport for the microphone, browser or phone.

```python
import os
from roomkit_providers.realtime.deepgram import DeepgramAgentConfig, DeepgramAgentProvider
from roomkit_providers.realtime.elevenlabs import ElevenLabsRealtimeConfig, ElevenLabsRealtimeProvider

deepgram = DeepgramAgentProvider(DeepgramAgentConfig(
    api_key=os.environ["DEEPGRAM_API_KEY"],
    listen_model="nova-3",
    think_model="gpt-4o-mini",
    speak_model="aura-2-thalia-en",
))
elevenlabs = ElevenLabsRealtimeProvider(ElevenLabsRealtimeConfig(
    api_key=os.environ["ELEVENLABS_API_KEY"],
    agent_id=os.environ["ELEVENLABS_AGENT_ID"],
    requires_auth=True,
))
```

Pass one client to `RealtimeVoiceChannel`. Deepgram controls turn detection.
Change the prompt, tools or voice with `reconfigure()` to keep the call open.
For managed speech, `available_voices()` lists Aura voices offline.

For ElevenLabs set both channel rates to 16000 Hz, with mono PCM16. Declare
client tools in the agent dashboard and register the same names on the channel.
Choose the overrides before connecting. The agent keeps them for the whole call.
Use `await elevenlabs.list_voices()` to query the account. The class method
`available_voices()` works offline.

The old `roomkit.providers.deepgram` and `roomkit.providers.elevenlabs`
imports use compatibility clients. Move the config and provider imports
together to use the Rust implementation.

## Grok Realtime and Qwen Audio Live

Install `roomkit-providers>=0.21.0`. Both clients use the native extension
and send audio to the selected service. Keep credentials on the server.

```python
import os

from roomkit_providers.realtime.xai import XAIRealtimeConfig, XAIRealtimeProvider
from roomkit_providers.realtime.qwen import QwenLiveConfig, QwenLiveProvider

grok = XAIRealtimeProvider(XAIRealtimeConfig(api_key=os.environ["XAI_API_KEY"]))
qwen = QwenLiveProvider(QwenLiveConfig(
    api_key=os.environ["DASHSCOPE_API_KEY"],
    region="ap-southeast-1",
    frontend_tools=True,
))
```

Pass one provider to a `RealtimeVoiceChannel`. Grok supports web and X search.
Its evolving input captions yield one final transcript per utterance. Qwen
uses server VAD, mono PCM16 at 16 kHz in and 24 kHz out. Its frontend can
call RoomKit tools when enabled. Qwen handles hosted reasoning. Use
`turn_gap_s` to adjust the quiet period for each speaker (default 0.8 s).

From 0.34, `QwenLiveConfig.model` defaults to `qwen-audio-4-live`. Set it to
`qwen-audio-3.1-live` for the earlier model. With version 4:

- `backend_model=None` leaves every answer to the voice model.
- A system prompt replaces the service's own, so the provider adds the
  service's delegation policy after yours. Write your own in
  `delegation_policy`, or pass an empty text to add nothing.
- `idle_timeout_s` puts a session on standby after 5 to 60 seconds of
  silence. Standby is billed at half the rate. Speech wakes it.
- `provider_config={"history": [...]}` gives a new session the latest
  messages of an earlier conversation.

## Gemini Live voice

Use the same provider for both models. Set `GEMINI_API_KEY` on the server.
The Python default is `gemini-live-1`. To let the assistant talk while the
caller is speaking, select `gemini-live-duplex-1`.

```python
import os

from roomkit import RealtimeVoiceChannel
from roomkit_providers.realtime.gemini import GeminiLiveConfig, GeminiLiveProvider


def voice_channel(transport):
    config = GeminiLiveConfig(
        api_key=os.environ["GEMINI_API_KEY"],
        model="gemini-live-duplex-1",
    )
    return RealtimeVoiceChannel(
        "voice", provider=GeminiLiveProvider(config), transport=transport
    )
```

Pass your RoomKit audio transport to `voice_channel`. Audio is mono PCM16,
16 kHz in and 24 kHz out. The provider chooses the Google WebSocket endpoint.
For standard Live, set `server_vad=False` to bracket speech with
`send_activity_start` and `send_activity_end`. Duplex requires server VAD.
The native client needs no additional Google SDK. Live 1 accepts text and photos during a call.
Duplex accepts silent JPEG frames at up to one frame per second. Provide any
instructions and history before connecting.

When the conversation ends, call `await channel.end_session(session)`.
Duplex sends silence while the microphone is inactive and
[Google counts it as session time](https://aistudio.google.com/docs/live-api/duplex#websocket-keepalive).
Read the latest cumulative usage from `session.last_usage`.

## In a RoomKit agent

```python
from roomkit import AIChannel, RoomKit
from roomkit_providers.llm.openai import OpenAI, OpenAIConfig

config = OpenAIConfig(
    api_key="placeholder-not-a-key",
    model="local-model",
    base_url="http://localhost:11434/v1",
)
kit = RoomKit()
kit.register_channel(AIChannel("assistant", provider=OpenAI(config)))
```

[`roomkit_agent.py`](https://github.com/roomkit-live/roomkit-examples/blob/main/python/agents/providers/roomkit_agent.py) is a whole agent: it answers a message, calls a
tool on the way and streams its answer, against a stand-in server it starts
on a local port. [`local_server.py`](https://github.com/roomkit-live/roomkit-examples/blob/main/python/models/providers/local_server.py) asks the provider alone, as
RoomKit asks one: a context in, RoomKit's models out.
[`anthropic_agent.py`](https://github.com/roomkit-live/roomkit-examples/blob/main/python/agents/providers/anthropic_agent.py) is the same agent over `Anthropic`: the model
reasons, calls a tool, and the round goes back with its signed reasoning.

## One import per provider

The providers are filed by kind, then by vendor: `roomkit_providers.llm`
holds those of language models, one module each. A module holds the
provider's class, named for the vendor, and its configuration:

| Module | Class | Configuration |
| --- | --- | --- |
| `roomkit_providers.llm.openai` | `OpenAI` | `OpenAIConfig` |
| `roomkit_providers.llm.anthropic` | `Anthropic` | `AnthropicConfig` |
| `roomkit_providers.llm.vercel` | `Vercel` | `VercelConfig` |
| `roomkit_providers.llm.bedrock` | `Bedrock` | `BedrockConfig` |

`OpenAI` serves OpenAI's Chat Completions and Responses, and the servers
that speak them behind a base URL; `Anthropic`, Anthropic's Messages API and the servers
that speak it. What this guide says of `OpenAI` holds for `Anthropic`, with
its own names; [Anthropic](#anthropic) says what is its own.

## Switching from RoomKit's own provider

Change the import and the class's name. The network of the host stays as
it is: the provider reads from the environment what RoomKit's provider
reads there of proxies and of certificates, once, when it is built.

- **Proxies.** `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` and `NO_PROXY` are
  read as RoomKit's provider reads them, in upper or in lower case: a
  request goes through the proxy named for its endpoint's scheme, unless
  `NO_PROXY` exempts the host. A proxy's URL may carry a user and a
  password, which are sent to the proxy alone and appear in no failure.
- **Certificates.** A server's certificate is checked against the
  authorities of the file `SSL_CERT_FILE` names, else against those filed in
  the directories `SSL_CERT_DIR` names, else against the system's own. An
  endpoint whose certificate a private authority signed is reached as it is
  with RoomKit's provider.
- **When.** The environment is read when `OpenAI(...)` is called. A variable
  set or changed afterwards, in `os.environ` as anywhere else, changes
  nothing for that provider; one built later reads it.

Then check what does differ:

- **`OPENAI_BASE_URL`, `OPENAI_ORG_ID` and `OPENAI_PROJECT_ID` are not
  read.** RoomKit's provider reads them through the `openai` SDK. A host
  that relied on `OPENAI_BASE_URL` to reach another server, and gives no
  `base_url`, now reaches OpenAI's own endpoint and sends it its key: write
  the server in `base_url`.
- **A SOCKS proxy is refused.** RoomKit's provider takes `socks5://` once
  the `socksio` package is installed; this one is not built in an
  environment that names one, and says so.
- **The system's proxy settings are not read.** On macOS and on Windows,
  RoomKit's provider takes the proxies of the system's settings when no
  proxy variable is set; this one reads the variables alone.
- **A system with no certificate store** (a container without one) gets the
  public roots compiled into the package, where RoomKit's provider trusts
  nothing there. They are never added to a store that holds an authority.
- **A system certificate store that is there and cannot be read**: the
  provider is not built, and says which path, where RoomKit's provider is
  built all the same.
- **A proxy whose name holds another sign** than a letter, a digit, a
  hyphen, a dot or an underscore, or one at a link-local IPv6 address with a
  zone, is refused when the provider is built.
- **A certificate that is refused** fails in one of three sentences, where
  RoomKit's provider says `Connection error.` for each: `the provider's
  certificate is not trusted`, `the provider's certificate is not for its
  host name`, or `the provider's certificate has expired, or is not valid
  yet`. Both providers say the request is worth trying again.
- **A server's own certificate named by `SSL_CERT_FILE`** is not trusted: a
  certificate a server signed itself is no authority here, where RoomKit's
  provider trusts the server that shows it. Give the server a certificate
  issued by an authority of your own, and name that authority's
  certificate in the variable.

These certificate checks were verified on Linux.

```python
# from roomkit.providers.openai import OpenAIAIProvider, OpenAIConfig
from roomkit_providers.llm.openai import OpenAI, OpenAIConfig

provider = OpenAI(OpenAIConfig(api_key=..., model=...))
```

`OpenAI` also takes RoomKit's own `OpenAIConfig`, so that a host moves its
provider first and its configuration when it wants. The members are
RoomKit's, with RoomKit's types: `generate(context)` takes an `AIContext`
and gives an `AIResponse`, `generate_structured_stream(context)` yields
RoomKit's stream events, `generate_stream(context)` the answer's text,
`list_models()` and `available_models()` give `ModelInfo`, and
`catalog_entry()`, `context_window`, `model_name` and the `supports_*`
properties answer as RoomKit's provider does for the same configuration. A
failure is RoomKit's `ProviderError` or `ResponseSchemaError`, with the same
attributes.

What RoomKit records under a provider's `name` does not change with it.
`name` is `OpenAIAIProvider`, the name RoomKit's own provider goes by: the
`ai_provider` RoomKit stores with an answer, and the `provider` the metric
of the first token is labelled with, stay what they were. One label does
change: RoomKit labels the span of a generation, `llm.generate`, and an AI
channel's `info`, with the name of the provider's class, which is `OpenAI`
here.

### The time to the first token

Every provider of the package records it by one rule, as the metric
`roomkit.llm.ttfb_ms`, in `ms`, labelled with the provider's `name` and the
model, through the telemetry the channel gives its provider:

- **a stream** records it once, at its first text or reasoning that is not
  empty: never at a signature alone, a redacted block of reasoning, or a
  fragment of a call;
- **a whole answer** (`generate`) records it when the answer came, if the
  answer holds text or reasoning. An answer made of calls alone records
  nothing, and neither does a call that failed.

Two of RoomKit's own providers record a whole answer otherwise:

- RoomKit's OpenAI provider records it for every whole answer, one of tool
  calls alone too: with this package such an answer no longer records
  `roomkit.llm.ttfb_ms`. RoomKit's also records it as soon as the server
  answered, when that answer is then refused: an error object answered with
  a 200, a response schema the answer does not satisfy.
- RoomKit's Anthropic provider reads a stream inside `generate()` and
  records its first text or reasoning. Here the value of a whole answer is
  the time the whole answer took. RoomKit's has so recorded it for a
  `generate()` that then fails, after its first text: with this package
  such a call records nothing.

## The configuration

`OpenAIConfig` is a pydantic model with the fields, the defaults and the
validation of RoomKit's `OpenAIConfig`:

```python
OpenAIConfig(
    *,
    api_key=None,                              # "" sends no Authorization; None only beside token_source
    base_url=None,                             # None is OpenAI's own endpoint
    model,                                     # required
    max_tokens=1024,
    timeout=30.0,
    connect_timeout=5.0,
    max_retries=0,
    include_stream_usage=True,
    use_max_completion_tokens=False,           # unset: decided from the model
    supports_custom_temperature=True,          # unset: decided from the model
    reasoning_effort=None,
    default_headers=None,
    extra_body=None,
    supports_response_schema=None,
    supports_response_schema_with_tools=None,
    supports_reasoning_effort_with_tools=None,
    thinking_field=None,
    api="chat_completions",                    # or "responses"
    token_source=None,                         # an async callable that returns a bearer token
    tool_namespace=None,                       # (name, description), on the Responses API
)
```

It reads what RoomKit's reads, converts what RoomKit's converts, ignores an
argument it does not know and refuses what RoomKit's refuses, with
pydantic's `ValidationError`. The two switches a modern model decides on
OpenAI's own endpoint are decided when the configuration is built, unless
they were stated.

`repr` never shows the key, the value of a default header or of a member of
`extra_body`, nor more of a base URL than its scheme, its host and its
port: a path and a query may hold a gateway's token. RoomKit's own shows
all but the key. A refusal says what is refused and never shows the value
given, where pydantic's shows it by default, and RoomKit's with it: a
`ValidationError` here ends each line with `[type=...]` alone.

A base URL Python's URL reader refuses (a bracket that holds no address, a
character that reads as a delimiter of a URL) is refused when the
configuration is built, as RoomKit's refuses it, in words that do not repeat
the URL.

`api="responses"` has the provider ask `POST <base_url>/responses`, stateless
and always streamed; `tool_namespace` declares the tools under one namespace
there, and is refused on Chat Completions, as RoomKit refuses it.

`token_source` is a host's source of renewable bearer tokens: an async
callable, asked on the loop of the call before each request, the model
listing's included, and before each retry of one. Its token is sent in place of
`api_key`, which may then be left out. A source that raises, or returns
anything but a text that is not empty, fails the request before anything is
sent, finally (`before_request=True`, `retryable=False`): in the words of a
`ProviderError` it raised, else as "the token source gave no token", the
source's exception as the failure's cause. The key is never sent in a
token's place, and no failure repeats a token. An `Authorization` among
`default_headers` replaces the token, and the source is then not asked. The
source is neither serialized nor shown.

[Vercel and Bedrock](#amazon-ergo-on-vercel-and-bedrock) support a
`token_source` with Chat Completions. Other configurations such as
`XAIConfig` and `DeepSeekConfig` accept the same members as RoomKit's.
Those providers require their key for Chat Completions and reject
`api="responses"` and `token_source` with a `ValueError` at construction.

What a configuration does not hide:

- **A configuration its class refuses leaves what it was given in the
  frames of that refusal**: in pydantic's own, as RoomKit's does, and in
  the package's own `__init__` too. A traceback written with its frames'
  locals (`capture_locals`) shows it all there: a key given as text, the
  value of a header, a base URL with its password, a member of
  `extra_body`. A key given as a `SecretStr` is not shown; nothing covers
  the others. Where a configuration is built from such values, do not
  write a traceback's locals. A configuration the provider refuses as it is
  built, and a call that fails, leave none of them in a frame.
- **`model_dump()` and `model_dump_json()` show** the value of a header, a
  member of `extra_body` and the base URL whole, its password with it, as
  RoomKit's configuration does. They mask the key alone. `repr` is the form
  that hides the others.
- **A member of `extra_body` is no secret to a failure.** A server that
  repeats one in the message of its refusal is repeated: a failure's text is
  cleaned of the key, of the key a context lends, of a default header's
  value and of a base URL's user information.

The provider reads its configuration once, when it is built. A value the
provider cannot work with is refused then: a time below zero is a
`ValueError`, a base URL the provider would not send to is a
`ProviderError`.

## The provider

`OpenAI(config)` has the members of RoomKit's `AIProvider`:

| Member | |
| --- | --- |
| `name`, `model_name` | Properties: the name RoomKit records, and the configured model |
| `supports_vision`, `supports_streaming`, `supports_structured_streaming`, `supports_response_schema`, `supports_response_schema_with_tools`, `supports_deferred_tools` | Properties |
| `context_window`, `catalog_entry()` | The configured model's window and its entry in the catalogue, `None` for a model the catalogue does not know |
| `available_models()` | A class method: the curated catalogue, with no request |
| `await list_models()` | The models the endpoint lists |
| `await generate(context)` | One whole answer |
| `generate_stream(context)` | An async iterator over the answer's text |
| `generate_structured_stream(context)` | An async iterator over the answer's events |
| `await close()` | Awaited when the provider is no longer needed |

The provider's own README,
[`crates/roomkit-providers-openai`](../crates/roomkit-providers-openai/README.md),
says what it guarantees: the secrets a failure never repeats, the bounds on
what a server sends, where a request goes, and the timeouts.

### What crosses of a context

A context is written once, as JSON, for the Rust provider: its `messages`,
`system_prompt`, `temperature`, `max_tokens`, `thinking_budget`,
`enable_thinking`, `reasoning_effort`, `tools` and `response_schema`, with
everything they carry: images, deferred tools, a tool result's references,
reasoning with its signatures.

Its `metadata` does not cross. No provider reads anything of it but the
credential a host lends one request (`api_key`), and a host or a hook may
leave there what has no JSON form. That credential crosses apart, never
inside the JSON, and reaches a provider that reads one. OpenAI's does not,
here as in RoomKit: the configuration's key is the one sent.

### Streams

Nothing is sent before a stream's first item is asked for. From then on the
answer is read as it comes, at most 64 items ahead of those the program
took: a program that stops taking them stops the reading there. A failure is
raised after the items read before it.

Each time the stream is asked, it hands over every item already received,
and never waits to gather more: a burst of events costs a few crossings
between Rust and Python, not one each.

## Cancellation and lifetime

- **Cancelling the task** that awaits `generate`, `list_models` or the next
  item of a stream stops the request and closes its connection.
- **Closing a stream** (`await stream.aclose()`), leaving its `async for`
  with `break`, or no longer holding it closes its connection too.
- **The event loop is never held.** Every call that waits returns an
  awaitable; other coroutines run meanwhile.
- **A loop that is closed without cancelling its calls** does not stop
  them: each runs to its end or to its timeout, and what it gives is
  dropped. Cancel a call to stop it.
- **Event loops and threads.** One provider serves several event loops, one
  after the other or on several threads at once. Each call completes on the
  loop that made it. An answer that comes after its loop was closed is
  dropped.
- **The interpreter's exit** stops the calls still under way, which closes
  their connections, and waits for them to end. No call is made afterwards.
- **A forked process.** A child forked after its parent's first call cannot
  use a provider: the threads that carry the calls are not copied. The
  package refuses it in Python, with a `RuntimeError`, before it enters the
  native code: a call, a stream, a listing, a new provider or a new
  configuration, and the first import of a provider's module, whose class
  statement reads the catalogue. What a provider it inherited says of itself still
  answers, and so does the catalogue (`available_models()`); `close()` does
  nothing, and the child's exit waits for nothing.
  Make the first call after forking, or use the `spawn` or `forkserver`
  start method.

## Errors

| Exception | When |
| --- | --- |
| RoomKit's `ProviderError` (`roomkit.providers.ai.ProviderError`) | A call failed, a context was refused before it was sent, a provider could not be built, or the native code stopped on a defect, wherever it did: in a call, while a provider or a configuration is built. Its attributes: `retryable`, `provider`, `status_code`, `context_overflow`, `before_request`. Its text is `error.args[0]`; `str()` leads it with the provider and the status: `openai (401): ...` |
| RoomKit's `ResponseSchemaError` (`roomkit.providers.ai.ResponseSchemaError`) | A `ProviderError`: a response schema was set and no answer satisfying it can be returned. `reason` is `unsupported`, `refusal`, `truncated` or `invalid_json` |
| `ValueError` | A configuration's value the provider cannot work with. A configuration pydantic refuses is its `ValidationError`, a `ValueError` too |
| `TypeError` | A configuration that is not the provider's own: that of another provider, one derived from it |
| `RuntimeError` | A provider or a configuration used in a forked child, a call once the interpreter is exiting, or a call once the package lost the thread that hands its calls to Python (a defect, after which no call can complete in that process). `close()` raises neither |

## What a RoomKit user sees differently

What is sent and read is the Rust provider's. Its README lists
[where it differs on the wire](../crates/roomkit-providers-openai/README.md)
from RoomKit's Python provider; on a failure, for one, the text holds the
message, the type and the code of the server's error object, or what the
server says under `detail`, not its whole body. Beside the wire:

- **Another class name.** The class is `OpenAI`, where RoomKit's is
  `OpenAIAIProvider`: `type(provider).__name__` changes, which an AI
  channel's `info` shows and RoomKit labels the `llm.generate` span with.
  The provider's `name` does not.
- **A refused configuration says what is refused and never shows the value
  given**, where RoomKit's `ValidationError` shows it, a key given as text
  included: a line ends with `[type=missing]` here, with
  `[type=missing, input_value={'api_key': '...'}, input_type=dict]` there.
- **Custom HTTP transport.** Pass an `httpx2.AsyncBaseTransport` as
  `OpenAI(config, transport=transport)` to handle chat, streams and model
  listings on the calling event loop. It receives credentials and message
  bodies. Use only trusted transports. The client ignores proxy variables
  and sends every redirect through the transport. A policy can raise
  `ValueError` to refuse a request without retry. The provider closes the
  transport on `await provider.close()`. Omit this argument for native HTTP.
  The same option is available on Azure AI, Cerebras, DeepSeek, Kimi,
  LiteLLM, Meta, MiniMax, OpenRouter, Qwen, vLLM and xAI.
- **OpenAI's own configuration only.** The configuration of a provider
  derived from OpenAI's (a subclass of either `OpenAIConfig`) is refused
  with a `TypeError`: that provider's rules are not this one's.
- **Not made to be subclassed.** The provider has none of the private hooks
  RoomKit's is derived through, and no `openai` client: what it sends is
  decided in Rust. `provider._client` does not exist.
- **A context the contract refuses fails before it is sent**, with RoomKit's
  `ProviderError`, `before_request` set, which an AI channel catches. Each
  is one RoomKit's provider sends as it can: a message whose role is not
  `system`, `user`, `assistant` or `tool`; a `temperature` that is no
  number; a `max_tokens` below zero or from 2**32 on; a text that holds a
  lone surrogate; an object with no JSON form in a message's metadata or
  in a call's arguments.
- **Numbers past what JSON carries.** An integer outside 64 bits, in a
  tool's schema or in the arguments of a call a message replays, is read as
  a float and sent as one, where RoomKit keeps its digits: with a schema
  typed `integer`, the channel then refuses the call the model writes. A
  NaN among a call's arguments is sent as `null`.
- **A defect of the provider is a failure of the call.** A panic in the
  native code is RoomKit's `ProviderError`, final, never an answer cut
  short, and never an exception outside `Exception`: in a call, in a
  stream's reading, while a provider or a configuration is built. A stream
  that closes without its end fails.
- **The key a context lends one request** (`metadata["api_key"]`) is in no
  failure of that request, in any form its text may hold it in, as the
  configuration's is in none. A key shorter than 8 characters is not
  searched for.
- **A response's `tasks` and `observations` stay empty**: the provider fills
  neither, as RoomKit's does not.
- **The time to the first token** is recorded by one rule for every
  provider, which differs from RoomKit's own for a whole answer:
  [above](#the-time-to-the-first-token).
- **`list_models` fails with RoomKit's `ProviderError`**, where RoomKit's
  provider raises the openai SDK's error or a raw exception.
- **`close()`** releases nothing by itself: the connections close when the
  provider is no longer held. RoomKit's closes its HTTP client.
- **A forked process and the interpreter's exit** are refused with a
  `RuntimeError`, as [above](#cancellation-and-lifetime).
- **Its own threads.** The provider runs its calls on four threads, looks
  names up on four more at most, and hands what the calls give to Python on
  one, whatever the number of calls. That one thread hands every call that
  ended while it waited for the interpreter's lock under one hold of it;
  where other Python threads keep the lock busy, the calls wait for it as
  any Python thread does. A request takes again an idle connection for
  5 seconds, as with RoomKit's client, and 100 are kept for a host at most;
  one left idle is closed between 5 and 10 seconds after its last request.
- **`User-Agent`** is `roomkit-providers/<version>`, where RoomKit's
  provider sends the openai SDK's; a `default_headers` entry replaces it.
- **The `openai` SDK is not needed.** The provider runs without RoomKit's
  `openai` extra.

## Anthropic

```python
# from roomkit.providers.anthropic import AnthropicAIProvider, AnthropicConfig
from roomkit_providers.llm.anthropic import Anthropic, AnthropicConfig

provider = Anthropic(AnthropicConfig(api_key=..., model=...))
```

`AnthropicConfig` has the fields, the defaults and the validation of
RoomKit's `AnthropicConfig`, and `Anthropic` takes RoomKit's own too:

```python
AnthropicConfig(
    *,
    api_key,                             # required
    model,                               # required
    max_tokens=1024,
    timeout=60.0,
    connect_timeout=5.0,
    max_retries=0,
    base_url=None,                       # None is Anthropic's own endpoint
    extra_headers=None,
    enable_prompt_caching=True,
    use_adaptive_thinking=False,         # unset: decided from the model
    supports_custom_temperature=True,    # unset: decided from the model
)
```

A base URL is kept as RoomKit's configuration keeps it: without the white
space around it, the slashes that end it and a `/v1/messages` it ends with.
`repr` shows neither the key, nor an extra header's value, nor more of the
base URL than its scheme, its host and its port.

What this guide says of `OpenAI` holds for `Anthropic`: the members of an
`AIProvider`, what crosses of a context, streams, cancellation and lifetime,
the errors, the environment read when the provider is built. `name` is
`AnthropicAIProvider`, the name RoomKit's own provider goes by; the class
is `Anthropic`. What is Anthropic's own:

- **The key a context lends one request** (`metadata["api_key"]`) is sent,
  in `x-api-key`, in place of the configuration's, for that request alone.
  It is in no failure of that request. One HTTP client serves every key,
  where RoomKit's provider keeps a client of its SDK for each of the last
  eight keys.
- **A request with no key at all**, none in the configuration, none lent
  and no credential among the extra headers, fails before it is sent.
- **Reasoning** comes back as RoomKit's thinking parts, each with its
  signature, a redacted block as its opaque data, and goes back to the
  model unchanged in the next round.
- **Deferred tools.** `supports_deferred_tools` is the catalogue's answer
  for the model on Anthropic's own endpoint, and false behind another base
  URL.
- **The time to the first token of a whole answer** is the time the whole
  answer took, and a call that failed records none:
  [above](#the-time-to-the-first-token).
- **An empty or blank base URL** is refused when the provider is built,
  with a `ProviderError`. RoomKit's reads it as Anthropic's own endpoint:
  leave `base_url` out for that one.
- **On the wire** the provider does as RoomKit's on 309 of the 377 cases
  recorded from it, and says why it differs on each of the others: its
  README,
  [`crates/roomkit-providers-anthropic`](../crates/roomkit-providers-anthropic/README.md),
  lists them. For a host the ones that show most: a redirect is not
  followed; a stream that ends with neither a stop reason nor the event
  that ends its message fails, a failure worth a new request, where
  RoomKit's reads it as complete; `list_models` fails with RoomKit's
  `ProviderError`, where RoomKit's raises its SDK's error; a failure's text
  is the provider's own sentence, with the type and the message of the
  server's error object.
- **The `anthropic` SDK is not needed.** The provider runs without
  RoomKit's `anthropic` extra.

## Decision classifiers

The wheel includes the [decision providers](classifiers.md).
Use RoomKit's own `YesNoQuestion`, `ChoiceQuestion` and `ScoreQuestion` in one
call to `classify(state, questions)`. Read the probability, selected label or
expected level with `answers.yes(name)`, `answers.choice(name)` and
`answers.score(name)`.

For NVIDIA Nemotron 3.5 Decision, choose where the conversation is processed.

- [MLXClassifier](../crates/roomkit-providers-mlx/README.md#python) runs locally
  on Apple silicon with a checkpoint directory and a dedicated interpreter.
- [SystemOneClassifier](../crates/roomkit-providers-system-one/README.md#python)
  sends a batch to the NVIDIA API or to a compatible server you run.

Use `async with` to release the model or the HTTP client after the last batch.
The [decision example](classifiers.md#test-a-classifier) checks all three question
types independently of speech recognition or a chat model.

## Fish Audio Realtime

The Python package includes the hosted Fish Audio `realtime-1-mini`
provider. With a RoomKit realtime transport available as `transport`, create
the channel and register it with your room.

```python
import os

from roomkit import RealtimeVoiceChannel, RoomKit
from roomkit_providers.realtime.fish_audio import FishAudioRealtimeConfig, FishAudioRealtimeProvider

config = FishAudioRealtimeConfig(api_key=os.environ["FISH_API_KEY"], language="fr-CA")
channel = RealtimeVoiceChannel(
    "voice",
    provider=FishAudioRealtimeProvider(config),
    transport=transport,
    voice=os.getenv("FISH_VOICE_ID"),
    system_prompt="Answer briefly in the caller's language.",
)
kit = RoomKit()
kit.register_channel(channel)
```

For a complete example with a demo order lookup, set `FISH_API_KEY`, use a
headset and run the following commands from the repository root.

```sh
python -m pip install 'roomkit[local-audio]>=0.123'
FISH_LANGUAGE=fr-CA python ../roomkit-examples/python/realtime/providers/fish_realtime.py
```

The [example](https://github.com/roomkit-live/roomkit-examples/blob/main/python/realtime/providers/fish_realtime.py) sends microphone audio to Fish
and ends the session on Ctrl+C or after two minutes. Connected time includes
silence. See the [Fish Audio guide](../crates/roomkit-providers-fish-audio/README.md)
for credentials, audio formats, language options and turn detection.

## Deepgram speech recognition

Starting with 0.9.0, the Python configuration defaults to Nova-2, English
and 300 ms of silence. Pass all settings by name. For a continuous stream
with a segment per speaker, use the following configuration.

```python
import os

from roomkit_providers.stt.deepgram import DeepgramSTTConfig, DeepgramSTTProvider

stt = DeepgramSTTProvider(
    DeepgramSTTConfig(
        api_key=os.environ["DEEPGRAM_API_KEY"],
        model="nova-3",
        language="multi",
        diarize_model="latest",
        endpointing=100,
    )
)
```

Use `await stt.transcribe(clip)` for decoded PCM16 or a remote
`AudioContent`. Deepgram fetches the HTTP or HTTPS URL. Iterate
`stt.transcribe_stream(chunks)` for live speech. Use `diarize=True`
alone for word labels or `diarize_model` alone for speaker segments.
Keep the stream open across turns when requesting segments.
`endpointing=False` disables silence endpointing.

Flux uses `transcribe_stream` with mono PCM. Choose `model="flux-general-multi"`
for an optional language hint and set `eot_threshold` or `eot_timeout_ms`
to tune turn detection. Close the provider with `await stt.close()`.
See the [Deepgram guide](../crates/roomkit-providers-deepgram/README.md)
for supported models and turn events.

## Sherpa-ONNX speech recognition

The native recognizer runs in the Python process. Install the CPU runtime
and download one model before going offline.

```sh
python -m pip install 'roomkit-providers[sherpa-onnx]'
python -m roomkit_providers.local_models download zipformer-en-kroko-2025-08-06
```

```python
from roomkit.voice import AudioChunk
from roomkit_providers.stt.sherpa_onnx import SherpaOnnxSTTConfig, SherpaOnnxSTTProvider


async def recognize(pcm: bytes) -> str:
    settings = SherpaOnnxSTTConfig.from_local_model("zipformer-en-kroko-2025-08-06")
    stt = SherpaOnnxSTTProvider(settings)
    try:
        await stt.warmup()
        result = await stt.transcribe(AudioChunk(data=pcm, sample_rate=16000))
        return result.text
    finally:
        await stt.close()
```

Pass mono signed little-endian PCM16, without a WAV header. To use a
different export, provide the trusted local paths `tokens`, `encoder`,
`decoder` and, for transducers, `joiner` by keyword. Check the license of
the chosen weights. Only load compatible models from trusted sources.
Native code can terminate the process on incompatible graphs.

- Streaming transducers yield partial and final results from
  `transcribe_stream(chunks)`. For a multilingual transducer, set
  `stream_language="auto"` or a language code. A call can override that
  prompt with `language=`. Each stream has its own decoder.
- A transducer with `model_type="nemo_transducer"` (Parakeet TDT),
  `mode="whisper"` and `mode="moonshine"` (v2, merged decoder) take
  complete passages and support batch previews. Whisper also accepts
  `task="translate"` to translate speech to English.

For Qwen3-ASR, unpack the [pinned INT8 export](../crates/roomkit-providers-sherpa-onnx/README.md#qwen3-asr)
and point `root` at the directory containing the three graphs and the
tokenizer. Keep all four paths local and trusted.

```python
from pathlib import Path

from roomkit_providers.stt.sherpa_onnx import SherpaOnnxSTTConfig, SherpaOnnxSTTProvider

root = Path("sherpa-onnx-qwen3-asr-0.6B-int8-2026-03-25")
config = SherpaOnnxSTTConfig(
    mode="qwen3_asr",
    conv_frontend=str(root / "conv_frontend.onnx"),
    encoder=str(root / "encoder.int8.onnx"),
    decoder=str(root / "decoder.int8.onnx"),
    tokenizer=str(root / "tokenizer"),
    language="",
)
stt = SherpaOnnxSTTProvider(config)
```

Pass `language=""` for automatic detection. The default for manually
configured graphs is English. Use `await stt.transcribe(chunk, language="fr-CA")`
to hint French for one passage, and `await stt.close()` after the last one.
A language hint does not guarantee translation. Qwen3-ASR uses batch
recognition. With a local VAD, set `stt_mode="batch"` on the voice channel
to decode once at the end of each utterance.

The CPU extra installs `sherpa-onnx-core==2.0.4`. For CUDA, install the base
package and the [upstream CUDA wheel](https://k2-fsa.github.io/sherpa/onnx/cuda.html)
for sherpa-onnx 2.0.4 in a separate environment. That wheel includes
the native runtime in the same directory as the CPU package. Avoid
installing both. Set `provider="cuda"` and verify GPU use during a
transcription. If the local CUDA or cuDNN libraries are incompatible,
Sherpa can report a fallback to CPU. For a missing `cudaLibraryGetKernel`
symbol, check which `libcudart.so.12` the process loads. The CUDA 12 build
was tested with CUDA Runtime 12.9.79 and cuDNN 9.

Keep all Sherpa stages in a process on 2.0.4. Sherpa 2
[removed its built-in eSpeak frontend](https://github.com/k2-fsa/sherpa-onnx/pull/4055).
Older Piper exports that expect this frontend can return empty audio.
For local English synthesis alongside the recognizer, cache the 31M checkpoint
once and use the independent [Phonon provider](../crates/roomkit-providers-phonon/README.md#python).

```sh
uvx --from huggingface-hub hf download gradium/phonon-31m-en config.json tokenizer.json model.q8.gguf default-voice.safetensors
```

## Gemini speech recognition

Use the Live recognizer for mono PCM16 from a microphone. It returns interim
and final captions. Set `language_codes` for hints or pass `language=` on
the call to override them. In SMART mode the service can revise earlier text.

```python
import os
from roomkit_providers.stt.gemini import (
    GeminiSTTConfig, GeminiSTTProvider,
    GeminiTranscribeConfig, GeminiTranscribeProvider,
)

key = os.environ["GEMINI_API_KEY"]
live = GeminiTranscribeProvider(GeminiTranscribeConfig(api_key=key))
recordings = GeminiSTTProvider(GeminiSTTConfig(
    api_key=key, model="gemini-transcribe-1", speaker_segments=True,
))
```

In an async function, iterate over `live.transcribe_stream(chunks)` or
use `await recordings.transcribe_recording(path)` for a whole file.
Close each client with `await client.close()` when done.
The Live default is `gemini-3.5-transcribe-live`. You can also select
`gemini-transcribe-live-1`. For recordings the default `gemini-3.8-flash`
accepts a prompt and returns speaker turns. The dedicated recognizers
`gemini-3.5-transcribe` and `gemini-transcribe-1` accept no prompt and
return timed words by default. For SMART mode or custom vocabulary on a
dedicated recognizer, disable both `word_timestamps` and `diarize`.
Vocabulary also needs a language.

Trusted file paths above 15 MiB use a temporary Gemini Files upload by
default. The client requests deletion after transcription, including on
service errors. Inline audio and existing Google Files URIs never trigger
deletion. An `AudioContent` URL cannot open local paths. Pass a trusted
`Path` directly to read a local file. Service failures raise
`roomkit_providers.stt.STTError` with status and retryability when available.

## Azure MAI speech recognition

Use the [Azure MAI recognizer](../crates/roomkit-providers-azure/README.md)
with the resource URL and key of your Microsoft Foundry deployment.

```python
import os
from roomkit_providers.stt.azure_mai import AzureMAISTTConfig, AzureMAISTTProvider

config = AzureMAISTTConfig(
    endpoint=os.environ["AZURE_MAI_ENDPOINT"],
    api_key=os.environ["AZURE_SPEECH_KEY"],
    language="fr-CA",
)
stt = AzureMAISTTProvider(config)
```

Omit `language` for automatic detection. Use
`AzureMAISTTConfig.supported_languages()` for the accepted hints.
Use local VAD to stream one utterance at a time. Each partial replaces
the previous text. Keep iterating after the final result to observe a
microphone failure. Catch `roomkit_providers.stt.STTError` for service
failures.

## Rime speech recognition

Use the [Rime recognizer](../crates/roomkit-providers-rime/README.md) for one
utterance at a time. End each stream with local VAD or a final chunk.

```python
import os
from roomkit_providers.stt.rime import RimeSTTConfig, RimeSTTProvider

config = RimeSTTConfig(api_key=os.environ["RIME_API_KEY"], language="auto")
stt = RimeSTTProvider(config)
```

Pass `language="fr-CA"` to `await stt.transcribe(audio, language="fr-CA")`
to select French for one recording. The default without a language setting is
English. Use `RimeSTTConfig.supported_languages()` for the 13 language codes.
The default `written` mode works across the catalog. The service limits
`tagged` to German, English, Spanish, French, Italian and Dutch. Indonesian
requires `written`. When using detection, the service checks the mode against
the detected language.

Replace the previous partial as each hypothesis arrives. Commit only a final
result. Catch `roomkit_providers.stt.STTError` for service errors and inspect
`error_type`, `retryable` and the optional `request_id`. Close the recognizer
with `await stt.close()` when finished.

## Qwen Audio speech

[Qwen Audio](../crates/roomkit-providers-qwen/README.md) covers recognition,
synthesis and voice cloning on QwenCloud, from version 0.34. A key belongs to
one region: Singapore by default, or `region="cn-beijing"`.

```python
import os
from roomkit_providers.stt.qwen_audio import QwenAudioSTTConfig, QwenAudioSTTProvider
from roomkit_providers.tts.qwen_audio import QwenAudioTTSConfig, QwenAudioTTSProvider

key = os.environ["DASHSCOPE_API_KEY"]
stt = QwenAudioSTTProvider(QwenAudioSTTConfig(api_key=key, language_hints=["fr"]))
tts = QwenAudioTTSProvider(QwenAudioTTSConfig(api_key=key, language="fr"))
```

`stt` follows a microphone turn after turn and marks the end of each
sentence. In French and other languages without interim text, only complete
sentences arrive. It also transcribes recordings of up to five minutes,
inline or at an HTTPS address, and names their speakers with `diarize=True`.

`tts` starts to speak before the text is complete. Choose a voice among
`QwenAudioTTSProvider.available_voices()`, describe a style in
`instructions` and set `smart_normalization=False` for an earlier first sound.

To clone a voice, the person must have agreed to it. The service does not
verify that, so cloning is refused until you declare it:

```python
from pathlib import Path
from roomkit_providers.tts.qwen_audio_library import QwenVoiceLibrary, QwenVoiceLibraryConfig

library = QwenVoiceLibrary(QwenVoiceLibraryConfig(api_key=key, consent_established=True))
made = await library.replicate_voice(Path("anna.wav"), Path("consent.wav"), name="anna")
clip = await tts.synthesize("Bonjour.", voice=made.voice.id)
```

A voice works with its `target_model` only. Set it to `qwen-audio-4-live`
for a voice of Qwen Audio Live.

## Voxtral speech recognition

The Rust client sends audio to Mistral. Use one recognizer for
[recordings](https://docs.mistral.ai/studio/audio/speech-to-text/transcribe-files)
and [live audio](https://docs.mistral.ai/studio/audio/speech-to-text/transcribe-in-realtime).

```python
import os
from roomkit_providers.stt.voxtral import VoxtralSTTConfig, VoxtralSTTProvider

config = VoxtralSTTConfig(
    api_key=os.environ["MISTRAL_API_KEY"],
    languages=["fr", "en"],
    diarize=True,
    turn_detection=None,
)
stt = VoxtralSTTProvider(config)
```

Use `language="fr"` for one language or `languages` for two to five
candidates. A per-call hint replaces either setting. To name speakers,
supply `speaker_references` as a mapping of names to clip bytes. Both
endpoints send these clips to Mistral. Use up to eight recordings of
3 to 15 seconds each and protect the configuration like the source audio.

Leave out `diarize` and `turn_detection` for continuous model-driven turns.
Mini Realtime 3.1 requests the last words on `turn.end` and commits the
turn on `transcription.flush_done`. The default fallback wait is the
streaming delay plus 100 ms. With a local VAD, set `turn_detection=None`
and leave diarization off to get one final per utterance.

Catch `roomkit_providers.stt.STTError` for recognition failures. Inspect
`status_code`, `retryable`, `code` and `error_type`. If capture fails, the
iterator delivers any pending final before propagating the capture error.

## Gradium speech recognition

The Rust client runs inside Python and sends mono PCM16 to Gradium over
a WebSocket. Use the input sample rate, with no conversion to 24 kHz.
For live conversations, keep the stream open between turns.

```python
import os

from roomkit_providers.stt.gradium import GradiumSTTConfig, GradiumSTTProvider


async def transcribe(microphone):
    stt = GradiumSTTProvider(
        GradiumSTTConfig(
            api_key=os.environ["GRADIUM_API_KEY"],
            language="en",
            connect_buffer_ms=0,
            vad_threshold=0.5,
            vad_steps=3,
        )
    )
    try:
        async for result in stt.transcribe_stream(microphone):
            if result.is_final:
                print(result.text)
    finally:
        await stt.close()
```

`microphone` yields RoomKit `AudioChunk` objects. For a recording, use
`await stt.transcribe(chunk)` or pass an `AudioFrame`. Decode file containers
and compressed audio first. URL input is unsupported. Pass `language=`
to either method to override the configured language for one request.

Set `connect_buffer_ms` to collect audio before connecting. A short recording
still sends its last samples. The client sends real audio from the first block
and leaves model lookahead to Gradium. For explicit endpointing, the example
uses three consecutive inactivity predictions above 0.5. A matching flush
acknowledgement confirms the final, including any late words.

Catch `roomkit_providers.stt.STTError` for connection and transcription
failures. The HTTP status of a refused WebSocket handshake is available
as `status_code`. See the [Gradium guide](../crates/roomkit-providers-gradium/README.md)
for the supported rates and turn settings.

## Meta speech recognition

Import `MetaSttConfig` and `MetaSttProvider` from `roomkit_providers.stt.meta`.
The Rust client sends audio to Meta Muse Voice Transcribe. Use
`MetaSttConfig(api_key=os.environ["META_API_KEY"], mode="DIARIZATION")`
for a continuous stream with speaker labels. Use `PUSH_TO_TALK` when
RoomKit already detects the end of each turn. Starting with 0.8.0, catch
`roomkit_providers.stt.STTError` to inspect the HTTP status and retry policy.
The [Meta guide](../crates/roomkit-providers-meta/README.md) covers the
supported inputs and timeout settings.

## Local speech recognition

Import `TranscribeCppSTTProvider` from `roomkit_providers.stt.transcribe_cpp`
to run a local Cohere Transcribe 2 or Nano GGUF in the Python process.
The [transcribe.cpp guide](../crates/roomkit-providers-transcribe-cpp/README.md)
covers device selection, Vulkan builds and WAV transcription.

`TinyAsrSTTProvider` from `roomkit_providers.stt.tinyasr` runs a 37 MB pack of
languages on CPU. The [TinyASR guide](../crates/roomkit-providers-tinyasr/README.md#speech-recognition)
covers the weights and the spoken languages.

`VoskSTTProvider` from `roomkit_providers.stt.vosk` streams speech on CPU and can
listen for a list of phrases alone, for fixed commands and short answers. Install
`roomkit-providers[vosk]`, which brings the library. The [Vosk guide](../crates/roomkit-providers-vosk/README.md)
covers the model, the phrases and how the two recognizers compare.

The optional `parakeet` build exposes `roomkit_providers.stt.parakeet.ParakeetMultitalkerSTTProvider`. Give it the Multitalker TDT model directory and the Sortformer ONNX path. A voice channel with a local VAD submits each completed passage and publishes the words attributed to each speaker. Independent bindings have their own speaker labels. See the [provider guide](../crates/roomkit-providers-nemotron/README.md#python) for installation and a channel example.

## Remote speech synthesis

Install `roomkit-providers>=0.13.0`. The configuration and provider names
stay the same. Replace imports from `roomkit.voice.tts` with the matching
module and pass settings by name.

| Service | Python module |
| --- | --- |
| Azure Speech | `roomkit_providers.tts.azure_speech` |
| ElevenLabs | `roomkit_providers.tts.elevenlabs` |
| Fish Audio | `roomkit_providers.tts.fish_audio` |
| Fluxions | `roomkit_providers.tts.fluxions` |
| Gemini | `roomkit_providers.tts.gemini` |
| Gemini voice management and consent statements | `roomkit_providers.tts.gemini_library` |
| Gradium | `roomkit_providers.tts.gradium` |
| Grok | `roomkit_providers.tts.grok` |
| Qwen Audio | `roomkit_providers.tts.qwen_audio` |
| Qwen Audio voice cloning | `roomkit_providers.tts.qwen_audio_library` |
| Rime | `roomkit_providers.tts.rime` |
| Voxtral | `roomkit_providers.tts.voxtral` |

For Gemini voice replication supply separate sample and consent recordings
as 24 kHz, 16-bit mono WAVs. A rejected consent raises
`roomkit.voice.VoiceConsentError`. Handle it separately from transient
service failures, even when the service reports HTTP 500.

```python
import os

from roomkit.providers.ai import ProviderError
from roomkit_providers.tts.voxtral import VoxtralTTSConfig, VoxtralTTSProvider

tts = VoxtralTTSProvider(VoxtralTTSConfig(api_key=os.environ["MISTRAL_API_KEY"]))

async def play(text, output):
    try:
        async for chunk in tts.synthesize_stream(text):
            await output(chunk)
    except ProviderError as exc:
        print(exc.provider, exc.status_code, exc.retryable)
        raise
```

The status is `None` if there was no HTTP response. A 429 or a server error
can be retried. Check how much audio has already played before retrying.

## Local speech synthesis

The [Phonon provider](../crates/roomkit-providers-phonon/README.md#python)
uses the CPU and the same local checkpoints as RoomKit Assistant. The native
extension includes the runtime. Download the weights separately before use.

```python
from roomkit_providers.tts.phonon import PhononTTSConfig, PhononTTSProvider

tts = PhononTTSProvider(PhononTTSConfig(model="phonon-40m-fr", language="fr"))
```

Pass `tts` to a voice channel or call `await tts.synthesize("Bonjour !")`
in an async function. Call `await tts.close()` when finished. Existing callers
can pass a `PhononTTSConfig` from `roomkit.voice.tts` directly. For a catalog
voice such as Noémie, cache the voice in Assistant first or supply a local
`catalog` with the corresponding voice file.

The [NeuTTS Mini provider](../crates/roomkit-providers-neutts/README.md#python)
speaks nine languages with the library of Neuphonic's `neutts` package.
Read its license, then install the package and download the model first.
Use `library`, `model` and `voice` to select local resources. Mini rejects
the Nano and Air options for the backbone, codec, device and pre-buffer.
The optional `voices` value names a directory of Mini voices.

```python
from importlib.util import find_spec

from roomkit_providers.tts.neutts import NeuTTSConfig, NeuTTSProvider

library = find_spec("neutts").submodule_search_locations[0]
tts = NeuTTSProvider(NeuTTSConfig(library=library, language="fr"))
```

### Optional Python synthesis runtimes

Qwen3-TTS and Vui Nano run through their Python runtimes. Install the matching
extra in a dedicated environment. Importing either adapter does not load
PyTorch or fetch model weights.

```sh
pip install 'roomkit-providers[qwen-tts]'
# For Vui use Python 3.12 and a CUDA GPU.
pip install 'roomkit-providers[vui]'
```

```python
from roomkit_providers.tts.qwen3 import Qwen3TTSConfig, Qwen3TTSProvider, VoiceCloneConfig
from roomkit_providers.tts.vui import VuiTTSConfig, VuiTTSProvider, VuiVoice

reference = VoiceCloneConfig(ref_audio="reference.wav", ref_text="Welcome to the demo.")
qwen = Qwen3TTSProvider(Qwen3TTSConfig(voices={"demo": reference}))
vui = VuiTTSProvider(VuiTTSConfig(voices={"demo": VuiVoice(preset="maeve")}))
```

Only use a reference you have permission to use. Pass one synthesizer to
the voice channel. Vui can take the caller's audio as context. Close each
provider with `await tts.close()` to release its resources.

### ZONOS3 Mini

The [ZONOS3 Mini provider](../crates/roomkit-providers-zonos/README.md#python)
uses the server that runs Voice Studio. Call `await tts.list_voices()` to
discover speaker IDs and pass one to `await tts.synthesize(text, voice=voice.id)`.

```python
from roomkit_providers.tts.zonos import ZonosTTSConfig, ZonosTTSProvider

tts = ZonosTTSProvider(ZonosTTSConfig(language="fr-FR", speaker_mode="embedding"))
```

## Image providers

`roomkit_providers.image` holds the image providers (RFC §25), one module per
vendor, each a RoomKit `ImageProvider` that takes RoomKit's own configuration
of the vendor as well:

```python
from roomkit_providers.image.gemini import GeminiImage, GeminiImageConfig
from roomkit_providers.image.openai import OpenAIImage, OpenAIImageConfig

# from roomkit.providers.gemini import GeminiImageProvider, GeminiImageConfig
images = GeminiImage(GeminiImageConfig(api_key=...))
drawn = await images.generate_with_options("an origami fox", n=2, on_progress=told)
```

| Module | Provider | In place of RoomKit's |
| --- | --- | --- |
| `roomkit_providers.image.openai` | `OpenAIImage`, `OpenAIImageConfig` | `OpenAIImageProvider` |
| `roomkit_providers.image.azure` | `AzureImage`, `AzureImageConfig` | `AzureImageProvider` |
| `roomkit_providers.image.gemini` | `GeminiImage`, `GeminiImageConfig` | `GeminiImageProvider` |
| `roomkit_providers.image.openrouter` | `OpenRouterImage`, `OpenRouterImageConfig` | `OpenRouterImageProvider` |
| `roomkit_providers.image.xai` | `XAIImage`, `XAIImageConfig` | `XAIImageProvider` |
| `roomkit_providers.image.meta` | `MetaImage`, `MetaImageConfig` | `MetaImageProvider` |

- **Each attempt is told** to the progress callback as it moves, and the
  provider waits for the callback before it goes on, as RoomKit's do. The
  callbacks of attempts made at once run at once, each in a task of its
  own. A callback that raises fails the generation: an
  `ImageGenerationError` that keeps the images drawn, raised from the
  callback's exception where it is what failed the generation.
- **Cancelling the task** that awaits a generation stops its requests. Each
  attempt then in flight is told to the callback as `unknown` (the vendor may
  still bill it) before the cancellation goes on.
- **A failed generation no callback failed** is raised from nothing, where
  RoomKit's is raised from its provider's own failure: its attributes and
  its attempts are RoomKit's.
- **Image clients** accept a trusted HTTP transport through the `transport`
  parameter. `GeminiImage` translates the requested size on each request.
- **Failures** are RoomKit's: a `ValueError` for a request the model cannot
  serve, refused before anything is sent; an `ImageGenerationError`, with
  every attempt and the images kept, once a request was made; a
  `ProviderError` otherwise. A paid generation is never tried again on its
  own.

## Vision providers

`OpenAIVision` and `GeminiVision` implement RoomKit’s single-frame vision
contract. Call `await vision.analyze_frame(frame, prompt="Read the sign")`
and close the session with `await vision.close()`. Both bindings encode raw RGB24
and BGR24 frames as JPEG in Rust and support structured descriptions.
Decode video packets into pixel frames before requesting a description.

```python
from roomkit_providers.vision.openai import OpenAIVision, OpenAIVisionConfig

vision = OpenAIVision(OpenAIVisionConfig(base_url=local_url, model=local_model))
```

To supply your own HTTP policy, use `transport=` with a trusted
`httpx2.AsyncBaseTransport` in Python or `with_transport` in Rust. The
transport sees credentials and media. Parallel generation requests share
the transport for the lifetime of the provider.

## Email providers

`roomkit_providers.email` holds the email providers (RFC Appendix A.2), one
module per vendor, each a RoomKit `EmailProvider` that takes RoomKit's own
configuration of the vendor as well:

```python
from roomkit.channels import EmailChannel
from roomkit_providers.email.sendgrid import SendGrid, SendGridConfig

# from roomkit.providers.sendgrid import SendGridProvider, SendGridConfig
provider = SendGrid(SendGridConfig(api_key=..., from_email="desk@example.com"))
kit.register_channel(EmailChannel("email", provider=provider))
```

| Module | Provider | In place of RoomKit's |
| --- | --- | --- |
| `roomkit_providers.email.sendgrid` | `SendGrid`, `SendGridConfig` | `SendGridProvider` |
| `roomkit_providers.email.elasticemail` | `ElasticEmail`, `ElasticEmailConfig` | `ElasticEmailProvider` |

- **What is sent and given is RoomKit's**: the same request, the same
  `ProviderResult`, a refusal a failed result in RoomKit's words, and the
  same `roomkit.delivery.send_ms` measure on the telemetry the channel hands
  the provider, a send that fails after its request included.
- **A connection that failed** is a failed result whose error is the
  client's words, not httpx's.
- **A key a refusal repeats** is taken out of the result's error.
- **An answer of success that does not read** (Elastic Email) raises a
  `ProviderError`, where RoomKit's provider lets its reader's own exception
  through (`ValidationError`, `AttributeError`, `JSONDecodeError`).
- **`parse_inbound` raises `NotImplementedError`**, as RoomKit's does.

## SMS providers

`roomkit_providers.sms` holds the SMS providers (RFC Appendix A.1), one
module per vendor, each a RoomKit `SMSProvider` that takes RoomKit's own
configuration of the vendor as well, with the readers of its webhook:

```python
from roomkit.channels import SMSChannel
from roomkit_providers.sms.twilio import TwilioConfig, TwilioSMS, parse_twilio_webhook

# from roomkit.providers.twilio import TwilioSMSProvider, TwilioConfig, parse_twilio_webhook
provider = TwilioSMS(TwilioConfig(account_sid=..., auth_token=..., from_number="+15145551234"))
kit.register_channel(SMSChannel("sms", provider=provider))

# The webhook's endpoint: its signature first, then its message.
if provider.verify_signature(body, signature, url=url):
    await kit.process_inbound(parse_twilio_webhook(form, "sms"))
```

| Module | Provider and readers | In place of RoomKit's |
| --- | --- | --- |
| `roomkit_providers.sms.twilio` | `TwilioSMS`, `TwilioConfig`, `parse_twilio_webhook`, `extract_twilio_meta` | `TwilioSMSProvider` and its readers |
| `roomkit_providers.sms.sinch` | `SinchSMS`, `SinchConfig`, `parse_sinch_webhook`, `extract_sinch_meta` | `SinchSMSProvider` and its readers |
| `roomkit_providers.sms.telnyx` | `TelnyxSMS`, `TelnyxConfig`, `parse_telnyx_webhook`, `extract_telnyx_meta` | `TelnyxSMSProvider` and its readers |
| `roomkit_providers.sms.voicemeup` | `VoiceMeUpSMS`, `VoiceMeUpConfig`, `extract_voicemeup_meta` | `VoiceMeUpSMSProvider` and its reader |
| `roomkit_providers.sms` | `extract_sms_meta` | `roomkit.providers.sms.extract_sms_meta` |

Each method takes what RoomKit's provider of the vendor takes: Twilio's
`verify_signature` its `url`, Telnyx's constructor its `public_key` and its
check `tolerance_seconds`, VoiceMeUp's `parse_inbound` and `configure_mms`.

- **What is sent and given is RoomKit's**: the same requests, the same
  `ProviderResult`, a refusal a failed result in RoomKit's words, and the
  same `roomkit.delivery.send_ms` measure on the telemetry the channel hands
  the provider, one for each part of a text VoiceMeUp sends in parts.
- **A connection that failed** is a failed result whose error is the
  client's words, not httpx's; **a key a refusal repeats** is taken out of
  the result.
- **An answer of success that does not read** raises a `ProviderError`,
  where RoomKit's provider lets its reader's own exception through.
- **A signature check is safe where RoomKit's leaves a way open**: Twilio's
  checks a JSON body against the `bodySHA256` its URL names, Telnyx's reads
  its timestamp of ASCII digits alone and its signature of canonical
  base64 (RMK-2284).
- **A webhook's time is held in UTC** in the `WebhookMeta` a reader gives,
  a time of no zone read as UTC, where RoomKit's keeps it as written
  (RMK-2286); a field the meta holds as text that is no text is refused by
  the reader, where RoomKit's meta keeps it and its conversion refuses it.
- **A split MMS** is joined as RoomKit's provider joins it: the first part
  is kept, and its timer runs on the event loop running `parse_inbound`.
  With none running, the part waits for the rest however long it takes.
  The `roomkit.providers.voicemeup.sms` logger records the vendor and
  operation. Upgrade to 0.3.0 to keep phone numbers and correlation keys
  out of these logs. Callback exceptions go to `roomkit.tasks`.
- **What a check or a reader refuses** is Python's own class:
  `ValueError` (a webhook secret or a public key missing, a field of the
  wrong type), `TypeError`, and `NotImplementedError` for VoiceMeUp's
  signature check, VoiceMeUp signing no webhook.

## RCS providers

`roomkit_providers.rcs` holds the RCS providers (RFC Appendix A.7), one
module per vendor, each a RoomKit `RCSProvider` that takes RoomKit's own
configuration of the vendor as well, with the reader of its webhook:

```python
from roomkit.channels import RCSChannel
from roomkit_providers.rcs.telnyx import TelnyxRCS, TelnyxRCSConfig, parse_telnyx_rcs_webhook

# from roomkit.providers.telnyx import TelnyxRCSProvider, TelnyxRCSConfig
provider = TelnyxRCS(TelnyxRCSConfig(api_key=..., agent_id="brand_agent"), public_key=...)
kit.register_channel(RCSChannel("rcs", provider=provider))

if await provider.check_capability("+15145559999"):
    ...

# The webhook's endpoint: its signature first, then its message.
if provider.verify_signature(body, signature, timestamp):
    await kit.process_inbound(parse_telnyx_rcs_webhook(payload, "rcs"))
```

| Module | Provider and reader | In place of RoomKit's |
| --- | --- | --- |
| `roomkit_providers.rcs.twilio` | `TwilioRCS`, `TwilioRCSConfig`, `parse_twilio_rcs_webhook` | `TwilioRCSProvider` and its reader |
| `roomkit_providers.rcs.telnyx` | `TelnyxRCS`, `TelnyxRCSConfig`, `parse_telnyx_rcs_webhook` | `TelnyxRCSProvider` and its reader |

Each method takes what RoomKit's provider of the vendor takes: Twilio's
`verify_signature` its `url`, Telnyx's constructor its `public_key`, its
check `tolerance_seconds` and its reader `strict`.

- **Delivery** returns an `RCSDeliveryResult` and reports request time
  through `roomkit.delivery.send_ms`. Check `success` first. Twilio reports
  `rcs` and `fallback=False` on acceptance. Use the status callback to
  determine the actual delivery channel.
- **SMS fallback** depends on the provider. With `fallback=False`, Twilio
  prefixes the recipient with `rcs:`. Telnyx uses `/v2/messages` and sends
  the same request for either value. The adapter treats `data.type` equal
  to `RCS` or missing as RCS. Other values, including lowercase `rcs`,
  produce `channel_used="sms"` and `fallback=True`. A capability check
  cannot guarantee RCS-only delivery.
- **`check_capability`** answers as RoomKit's provider of the vendor:
  Telnyx asks Telnyx, a refusal or no answer being false; Twilio raises
  `NotImplementedError`, as RoomKit's does.
- **A connection that failed**, **a key a refusal repeats**, **an answer
  of success that does not read** and **a signature check** are as the SMS
  providers' (above).

## Messenger provider

`roomkit_providers.messenger.facebook` holds the Facebook Messenger
provider (RFC Appendix A.5), a RoomKit `MessengerProvider` that takes
RoomKit's own `MessengerConfig` as well, with the reader of its webhook:

```python
import json

from roomkit.channels import MessengerChannel
from roomkit_providers.messenger.facebook import (
    FacebookMessenger,
    MessengerConfig,
    parse_messenger_webhook,
)

provider = FacebookMessenger(
    MessengerConfig(page_access_token=page_access_token, app_secret=app_secret)
)
kit.register_channel(MessengerChannel("messenger", provider=provider))

# Verify the original bytes before decoding the request.
if provider.verify_signature(body, request.headers["X-Hub-Signature-256"]):
    for message in parse_messenger_webhook(json.loads(body), "messenger"):
        await kit.process_inbound(message)
```

- The webhook reader returns one message per text event and skips receipts.
  Each message keeps its own event in `raw_payload`. Version 0.3.0 preserves
  large integers in the original event, including values beyond 64 bits.
- Delivery preserves the order of composite parts and sends an attachment
  before its caption. The result lists accepted IDs in
  `metadata["sent_message_ids"]`. Once a part succeeds, a later failure
  stops delivery and prevents retrying the whole message.
- Graph refusals include a `graph_<code>` error and a retry decision.
  A successful HTTP response that cannot be read is a final
  `invalid_response`. A Graph error that repeats the page token is redacted.
- `verify_signature` raises `ValueError` without an app secret. Recreate
  the provider after rotating credentials.

## Telegram provider

The Python webhook reader keeps an independent copy of the original update
in `raw_payload`. Version 0.3.0 preserves integers beyond 64 bits in
that copy. Numbers outside the native JSON parser's range are
rejected before a message can be delivered.

`roomkit_providers.telegram.botapi` holds the Telegram Bot API provider
(RFC Appendix A.13), a RoomKit `TelegramProvider` that takes RoomKit's own
`TelegramConfig` as well, the Bot API's methods alone (`TelegramBotAPI`),
and the readers of a webhook:

```python
from roomkit.channels import TelegramChannel
from roomkit_providers.telegram.botapi import (
    TelegramBot,
    TelegramConfig,
    mentions_bot,
    parse_telegram_webhook,
)

# from roomkit.providers.telegram import TelegramBotProvider, TelegramConfig
provider = TelegramBot(TelegramConfig(bot_token=..., webhook_secret=...))
kit.register_channel(TelegramChannel("telegram", provider=provider))
await provider.set_webhook("https://bot.example.com/telegram")

# The webhook's endpoint: its secret token first, then its messages.
if provider.verify_signature(body, request.headers["X-Telegram-Bot-Api-Secret-Token"]):
    for message in parse_telegram_webhook(payload, "telegram"):
        await kit.process_inbound(message)
```

- **What is sent and given is RoomKit's**: a text's Markdown rendered as
  telegramify-markdown renders it, split under Telegram's limit, a code
  block of 40 lines or more sent as a document; the same `ProviderResult`,
  a refusal read as RoomKit's reads it (`telegram_<code>` and its
  description); the same `roomkit.delivery.send_ms` measure.
- **`rich_messages`** sends a text as Bot API 10.1 Rich Messages first,
  as telegramify-markdown's rich path writes them, and with entities where
  the first one is refused.
- **A file part's media type** is named from Python's own table of types,
  never from the host's `mime.types`.
- **`verify_signature`** raises `ValueError` without a secret, until
  `set_webhook` registers one, as RoomKit's does.
- **Edits and deletes** reach a message the bot sent, by the id Telegram gave
  it (`editMessageText`, `deleteMessage`, `deleteMessages`): a Telegram
  channel on it declares both.
- **The other readers** are `parse_telegram_message`, `parse_telegram_update`,
  `parse_telegram_callback` and `entity_text`, in the same module.
- **`TelegramMessageParts`**, **`TelegramUpdate`** and **`TelegramCallback`**
  are in `roomkit_providers.telegram`.

## Teams provider

`roomkit_providers.teams.botframework` holds the Microsoft Teams provider of
the Bot Framework (RFC Appendix A.6), a RoomKit `TeamsProvider` that takes
RoomKit's own `TeamsConfig` as well, with the readers of an activity. It
needs no botbuilder: the bot's token and the connector are the native
provider's.

```python
import asyncio

from roomkit.channels import TeamsChannel
from roomkit_providers.teams.botframework import (
    BotFrameworkTeams,
    TeamsConfig,
    parse_teams_webhook,
)

# from roomkit.providers.teams import BotFrameworkTeamsProvider, TeamsConfig
provider = BotFrameworkTeams(TeamsConfig(app_id=..., app_password=...))
kit.register_channel(TeamsChannel("teams", provider=provider))

# The messaging endpoint: its token first (it may fetch Microsoft's keys,
# which blocks), then the conversation kept and the messages read.
authorization = request.headers.get("Authorization", "")
if await asyncio.to_thread(provider.verify_signature, body, authorization):
    await provider.save_conversation_reference(payload)
    for message in parse_teams_webhook(payload, "teams"):
        await kit.process_inbound(message)
```

- **What is sent and given is RoomKit's**: the same activity, posted where
  botbuilder 4.17 posts it, a thread's reply to the thread's first message,
  the same `ProviderResult`, a refusal in msrest's words, the same
  `roomkit.delivery.send_ms` measure; a conversation started
  (`create_personal_conversation`, `create_channel_conversation`) and the
  roster (`get_member`, `list_members`) as RoomKit's.
- **The conversation store** is RoomKit's `ConversationReferenceStore`: the
  one given as `conversation_store`, the host's own, or an in-memory one.
  The provider reads and writes it in Python. Import `TeamsMember`,
  `ConversationReferenceStore` and `InMemoryConversationReferenceStore` from
  `roomkit_providers.teams`. The in-memory store forgets its references when
  the process ends.
- **Edits and deletes** reach an activity the bot sent, by the id Teams gave
  it (`updateActivity`, `deleteActivity`): a Teams channel on it declares both.
- **An activity is read** by `parse_teams_webhook`, `parse_teams_activity`,
  `parse_teams_reactions` and `is_bot_added`.
- **The bot's token** is asked of Microsoft Entra as MSAL asks it, a client
  secret or a certificate; a refusal says Entra's error and description in
  botbuilder's words. A request waits 120 seconds at most, where MSAL
  waits without bound.
- **An exception of a package the provider does not use** (msrest's,
  MSAL's) is a `RuntimeError` in the same words; a connection that failed
  is said in the provider's own words.

## HTTP webhook provider

`roomkit_providers.http.webhook` holds RoomKit's generic webhook provider, a
RoomKit `HTTPProvider` that takes RoomKit's own `HTTPProviderConfig` as
well, with the reader of what a caller posts to an application's endpoint:

```python
from roomkit.channels import HTTPChannel
from roomkit_providers.http.webhook import (
    HTTPProviderConfig,
    WebhookHTTP,
    parse_http_webhook,
)

# from roomkit.providers.http import WebhookHTTPProvider, HTTPProviderConfig
config = HTTPProviderConfig(webhook_url="https://hooks.example.com/roomkit", secret=...)
provider = WebhookHTTP(config)
kit.register_channel(HTTPChannel("webhook", provider=provider))

# The application's endpoint: who posts to it checked first, then its
# message.
await kit.process_inbound(parse_http_webhook(payload, "webhook"))
```

- **Custom delivery** accepts a trusted `httpx2.AsyncBaseTransport` via
  `WebhookHTTP(config, transport=transport)`. The transport receives the
  signed body on the caller's event loop. The client does not follow
  redirects or retry a refused request through another transport.
- **What is sent and given is RoomKit's**: the same envelope, written by
  Python's `json.dumps`, the same `X-RoomKit-Signature`, the same
  `ProviderResult`, a refusal in RoomKit's words (`invalid_request`,
  `auth_error`, `rate_limit`, `http_<status>`), and the same
  `roomkit.delivery.send_ms` measure.
- **A subclass** overrides `build_payload` and `build_headers`, reads its
  settings through `config`, and is named by its class, as RoomKit's: both
  methods run in Python, and the native provider posts what they build.
- **The URL** must name a public destination. The configuration checks it
  at construction. The default client resolves the host again on each send.
  Supply a transport that pins the checked address when accepting URLs
  from untrusted callers.
- **A timeout below zero, infinite or not a number** is refused: by this
  module's configuration when it is built, by RoomKit's when the provider is
  built (a `ValueError`), where RoomKit's provider takes it.
- **A connection that failed** is a failed result whose error is the
  client's words, not httpx's, as the SMS providers' (above).
- **A configured header's value past ASCII** is a failed result, no request
  sent, where RoomKit's provider lets httpx's `UnicodeEncodeError` out of
  `send`.
- **An answer that holds `NaN`**, which is no JSON, names no id; the message
  is delivered all the same, where RoomKit's reader takes `NaN`.
- **What `parse_http_webhook` refuses** raises `ValueError`, where RoomKit's
  raises `KeyError` for a payload with no `sender_id`. It refuses an empty
  `channel_id` and a payload that holds `NaN`, which RoomKit's reads.

## Discord provider

`roomkit_providers.discord.bot` holds the Discord bot and its gateway:
`DiscordGateway`, a RoomKit source, and `DiscordBot`, a RoomKit
`DiscordProvider` built over it, which sends while the gateway is
connected. Both take RoomKit's own `DiscordConfig` as well. They need no
discord.py: the gateway's connection and the REST API are the native
provider's.

```python
from roomkit.channels import DiscordChannel
from roomkit_providers.discord.bot import DiscordBot, DiscordConfig, DiscordGateway

# from roomkit.providers.discord import DiscordBotProvider, DiscordConfig
# from roomkit.sources import DiscordGatewaySource
gateway = DiscordGateway(DiscordConfig(bot_token=...), "discord", on_event=on_reaction)
kit.register_channel(DiscordChannel("discord", provider=DiscordBot(gateway)))
await kit.attach_source("discord", gateway)
```

- **What is sent and given is RoomKit's**: the requests discord.py sends,
  its rate limits and tries, the same `ProviderResult`, a refusal in
  discord.py's words, a request that got no answer in aiohttp's (`Server
  disconnected`, `[Errno 104] Connection reset by peer` on Linux,
  `Response payload is not completed: ...` for a body cut after its head
  by a close, `TimeoutError`), but for a connection that cannot be made
  and a body cut by a reset (below), the same
  `roomkit.delivery.send_ms` measure, and the same warning of a send
  Discord refused or that got no answer (`Discord send failed: ...`,
  `Discord channel lookup failed: ...`), logged on RoomKit's
  `roomkit.providers.discord`. RoomKit's provider also has a DEBUG line,
  `Failed to decode data URI for Discord upload`, that its send never
  reaches: a `data:` URI that does not decode is refused before. The bot
  has no such line. A GET or a PUT (the channel's lookup, the
  reaction's read of the message and its put) whose connection was lost
  or reset before the head of its answer is sent once more, as aiohttp
  sends it; one whose body was cut is not.
- **What the gateway emits is RoomKit's**: each message read as
  `parse_discord_message` reads it, each reaction handed to `on_event` as
  the same dict, the bot's own dropped, each event handled in a task of
  its own, as discord.py dispatches them. Each line RoomKit's source logs
  (ready, stopped, the close of a stop that failed) is logged on RoomKit's
  `roomkit.sources.discord`, in its words, at its level. One DEBUG line on
  that logger is the gateway's own: `Waiting for the Discord gateway
  failed`, where its wait for the native gateway's connection raised,
  which RoomKit's source does not wait for. A stop is RoomKit's: a close
  of code 4000, the connection ended without waiting for Discord's
  answer, and no ready line once it is asked. One line of RoomKit's is
  not logged: stopped while discord.py waits for its guilds, RoomKit's
  client logs an ERROR on `asyncio` as that wait ends (`Task exception
  was never retrieved`, an `AttributeError` of the closed client). An
  exception of a `parser` or of `on_event` is logged as discord.py logs
  it, on `discord.client`: `Ignoring exception in on_message` (or
  `on_raw_reaction_add`, `on_raw_reaction_remove`); so is a message whose
  first attachment RoomKit's `MediaContent` refuses (an `ftp:`, `file:` or
  relative URL), with the `ValidationError` RoomKit's parser raises. A
  payload of the gateway that does not read, which stops discord.py's
  reader, is skipped and the reading goes on.
- **No `client`**: the gateway holds no `discord.Client`. A `parser` is
  handed the package's `DiscordMessage` (from `roomkit_providers.discord`),
  which carries what RoomKit's parser reads of discord.py's message, its
  ids integers, and the bot's user id. RoomKit's `parse_discord_message`
  reads it too. It and its author, channel and guild are equal by their
  id, and hashed by it, as discord.py's; a direct message's channel has the
  name `""`, where discord.py's `DMChannel` has no `name`.
- **`default_message_parser`**, in the same module, builds a parser for one
  channel, as RoomKit's function of the same name does.
- **The readers hold a name as text**: `parse_discord_message` reads any
  object that carries discord.py's attributes as RoomKit's does, but a name
  (the author's, the channel's) or a later attachment's URL that is no text
  is read as its text, and None as `""`, where RoomKit's metadata keeps the
  value as it is.
- **A channel id that is empty, or starts or ends with whitespace,** is
  refused with `ValueError` when the gateway is built and by
  `parse_discord_message`, where RoomKit's takes it there and refuses it
  when the channel is registered: the native gateway and reader hold the
  core's channel id, which refuses it.
- **A second `start`** while one runs raises RoomKit's `ProviderError`
  (`discord: the gateway is started already`) and leaves the running one
  as it is.
- **A reaction Discord refuses** (an unknown message, channel or emoji, a
  missing permission) raises RoomKit's `ProviderError` with Discord's
  status and discord.py's words, where RoomKit's lets discord.py's
  `NotFound`, `Forbidden` or `HTTPException` out.
- **A connection that cannot be made** fails `send` in the client's words
  (`the connection to the provider failed`), where RoomKit's result
  carries aiohttp's (`Cannot connect to host discord.com:443 ssl:default
  [...]`), which name the address and the system's reason the client does
  not tell: a difference kept, by the maintainer's decision. In
  `send_reaction`, a request that got no answer raises
  RoomKit's `ProviderError` in the client's words, where RoomKit's lets
  aiohttp's exception out.
- **A body cut after its head by a reset** fails in the client's words as
  well (`the connection to the provider failed`), where RoomKit's carry
  aiohttp's, the cut's and the reset's joined (`Response payload is not
  completed: <ContentLengthError: ...>. ConnectionResetError(104,
  'Connection reset by peer')`): a difference of words kept, as for a
  connection that cannot be made. The requests sent are the same; neither
  sends the request again.
- **Discord closing the gateway for good** ends `start` in an exception,
  the source in `ERROR` with `str()` of it, as RoomKit's; the exception
  differs. RoomKit's source logs in over REST first: a bad token raises
  `discord.LoginFailure("Improper token has been passed.")` there, before
  any gateway; a gateway closed with 4004 raises
  `discord.ConnectionClosed("Shard ID None WebSocket closed with 4004")`,
  with 4014 `discord.PrivilegedIntentsRequired`. The package's gateway does
  no REST login: a bad token is the gateway's 4004, and every close for
  good raises RoomKit's `ProviderError` with Discord's code and reason
  (`Discord closed the gateway's connection: 4004 Authentication
  failed.`).

## Buzz provider

`roomkit_providers.buzz.relay` holds Buzz's relay source and its provider:
`BuzzRelay`, a RoomKit source, and `Buzz`, a RoomKit `BuzzRelayProvider`
built over it, which posts as the source's agent through the relay's HTTP
bridge. Both take RoomKit's own `BuzzConfig` as well. They need no
buzzkit: the relay's connection, the bridge and the events' signatures are
the native provider's.

```python
from roomkit.channels import BuzzChannel
from roomkit.providers.buzz import BuzzAgent
from roomkit_providers.buzz.relay import Buzz, BuzzConfig, BuzzRelay

# from roomkit.providers.buzz import BuzzConfig, BuzzProvider
# from roomkit.sources import BuzzRelaySource
relay = BuzzRelay(BuzzConfig.from_env(), relay_channel_id=...)
kit.register_channel(BuzzChannel("buzz", provider=Buzz(relay)))
await BuzzAgent(kit, [relay]).run()
```

To run an application until its relay ends, use the native `BuzzAgent` with
`BuzzAgentStopCause`, from `roomkit_providers.buzz.agent`. Pass the relay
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

- **What is sent and given is RoomKit's**: the event posted, its NIP-98
  authorization, the same `ProviderResult`, and the same warning of a post
  that failed, logged on RoomKit's `roomkit.providers.buzz`.
- **What the source does is RoomKit's**: the frames it exchanges with the
  relay, its waits between connections, its statuses and health, each
  message emitted as RoomKit's `parse_buzz_event` reads it or as the host's
  `parser` does, each reaction handed to `on_event` and each command of the
  owner to `on_owner_command`. RoomKit's `BuzzAgent` runs it as it runs
  RoomKit's source: it takes the owner's commands over, and hears the source
  end when the relay closes for good (1008, the community deleted). Each
  line RoomKit's source logs is logged on RoomKit's `roomkit.sources.buzz`,
  in its words, at its level. What the host's `parser` or emit raises ends
  the connection in RoomKit's words of a failure, each URL's user
  information left out. A start cancelled without a stop closes the
  connection with no goodbye, as RoomKit's closes its client. A stop cut
  during its goodbye skips the rest of it and closes the connection before
  the cut goes on, as RoomKit's does. The configuration's `repr` shows the
  relay's URL as RoomKit's does, without its user information.
- **Where the native source differs from RoomKit's**, as the crate's
  replay names it: a relay's close of a code tungstenite does not accept
  (1014, or 999 on the wire) is read and echoed as 1002, where websockets
  reads 1014 and refuses 999 with a close of its own. A text that is no
  UTF-8 fails the connection with websockets' close, 1007, but
  tungstenite keeps no byte of it: a character its next byte breaks is
  worded as an invalid start byte, and a fragmented text's close carries
  no reason. tungstenite offers no extension, where websockets offers
  compression (`permessage-deflate`): a relay that compresses talks
  compressed to RoomKit's source and plain to the native one, and a
  message past the 1 MiB limit is closed on in other words: the native
  source names the size of the plain frame (`frame with <size> bytes
  exceeds limit of 1048576 bytes`), where websockets names the size of
  the compressed frame past the limit, and no size where only the
  message it decompresses is past it (`frame exceeds limit of 1048576
  bytes`). The replay's fake relay agrees to no extension, so its cases
  are plain to both.
- **No `client`**: the source holds no buzzkit `BuzzClient`; a host posts
  through `Buzz`.
- **The other readers** are `parse_buzz_reaction` and
  `default_message_parser`, in the same module.
- **No huddle names**: `huddle_announcement_parser` and
  `KIND_HUDDLE_STARTED` are not exported here; they come with the huddle
  work. RoomKit's own are taken as they are: `parser=` RoomKit's
  `huddle_announcement_parser`, with `kinds=[KIND_HUDDLE_STARTED]`.
- **Refused when built**, with `ValueError`, where RoomKit's source takes
  them: a channel id that is empty or starts or ends with whitespace, as
  the Discord gateway refuses it; a kind outside 0 to 65535.
- **A proxy variable httpx refuses** fails no source, as RoomKit's, and
  each connection in websockets' words; each post fails, as buzzkit's,
  which builds its HTTP client at each post, in httpx's words as RoomKit's
  provider gives them: the piece of the URL refused written `'***'`
  (`Invalid port: '***'`), a proxy of another scheme named without its
  user information. A proxy httpx takes is posted through as httpx writes
  it again: its port in its number (`+3128`, `3_128`, ` 3128`), its name in
  IDNA (`ü.example.` as `xn--tda.example.`). The variables are read
  once, when the provider is built.
- **Where a post through a proxy still differs from RoomKit's**:
  - A proxy with no host (`//u:pw@h:3128`, `http://u:pw@:3128`), or whose
    host the HTTP client does not read: a sign other than a letter, a
    digit, a hyphen, a dot or an underscore (`*`, `pro%20xy.example`), an
    IPv6 address with a zone (`[fe80::1%25eth0]`), five numbers
    (`1.2.3.4.5`), a label in IDNA's ASCII form that does not decode
    (`xn--zz.example`). RoomKit's provider posts through it and fails at
    the request, in the resolver's words (`[Errno -3] Temporary failure in
    name resolution`) or httpx's (`All connection attempts failed`); this
    one fails each post when it is built, in the HTTP client's words (`the
    provider cannot be built: a proxy the environment names does not read
    as a URL`).
  - A port past the last (`65536`) or below 0 (`-1`): RoomKit's provider
    fails each post at the request, in anyio's words (`unhandled errors in
    a TaskGroup (1 sub-exception)`); this one in the HTTP client's words.
  - A port in digits past ASCII (`３１２８`), which Python reads as its
    number: RoomKit's provider posts through the proxy at 3128; this one
    fails each post in the HTTP client's words.
  - A SOCKS proxy: RoomKit's provider fails each post in httpx's words
    where the `socksio` package is not installed (`Using SOCKS proxy, but
    the 'socksio' package is not installed. ...`), and posts through it
    where it is; this one fails each post in the HTTP client's words (`the
    environment names a SOCKS proxy, which is not supported`).
  - A name past ASCII is held to Python's IDNA codec as far as the HTTP
    client holds its rules: a symbol (`☃.example`), an old Hangul jamo
    (`ᄀ.example`) or a full-width letter (`ｐroxy.example`) fails each post
    as in RoomKit's provider (`Invalid IDNA hostname: '***'`). The codec's
    other rules are not held: RoomKit's provider fails each post on a name
    that breaks one, which this one posts through (a middle dot out of its
    context, `a·b.ü`; a character Unicode added after Python's database).
    A label already in IDNA's ASCII form is decoded and held to the same
    rules, as the codec does: one that does not decode (`xn--zz.ü`) or
    decodes to a character the codec refuses (`xn--n3h.ü`, a snowman) fails
    each post as in RoomKit's provider. RoomKit's provider posts through two
    names written right to left that fail each post here: one with a mark a
    later Unicode made left to right (U+1171E, U+1B3A, U+1B3C, U+1B42;
    `אᬺ.example`, or `xn--4db870i.ü` in IDNA's ASCII form), in httpx's
    words, and one beside a label that starts with a digit
    (`1a.שלום.example`), in the HTTP client's words, which checks the
    direction across the whole name. It also posts through a
    name whose label in IDNA's ASCII form has its one hyphen after `xn--`
    first (`xn---tda.ü`), which fails each post here in the HTTP client's
    words: its URL parser reads that hyphen as a digit, as RFC 3492 does.
  - `NO_PROXY` is read as httpx2 2.17 reads it, as for every other provider,
    where RoomKit's provider reads it with httpx 0.29 until buzzkit moves to
    httpx2. An entry httpx 0.29 refuses, so that RoomKit's provider fails
    each post (`Invalid port: '***'`, `Invalid IDNA hostname: '***'`), is
    read or ignored here, and this one posts: an address in brackets
    (`[::1]`) and a range (`fd00::/8`) exempt their addresses, an entry that
    does not read (`ü.example`, `a:b:c`) is ignored. An entry neither
    refuses may exempt other endpoints: `*.llm.example` exempts what is
    under the name, which httpx 0.29 sends through the proxy; `10.0.0.0/8`
    exempts its addresses, where httpx 0.29 exempts `10.0.0.0` alone; an
    entry with a path (`llm.example/path`) is ignored, where httpx 0.29
    exempts the name and what is under it. An entry httpx 0.29 reads and
    this one does not fails each post here in the client's words (`the
    provider cannot be built: an entry of NO_PROXY in the environment does
    not read`), where RoomKit's provider posts: a name in Punycode
    (`xn--bcher-kva.example`), a host in Punycode with a label IDNA does not
    read back (`https://.xn--bcher-kva.example`), an entry written as a URL
    whose name is past ASCII (`https://bücher.example`), a port written
    otherwise than in ASCII digits (`llm.example:+8443`).

## What is private

A name that starts with an underscore is private, the native module
`roomkit_providers._native` first, and so is a module whose name does: it
may change with no notice. The public names are those a provider's module
exports.

The native module carries one function for this repository's tests alone:
it builds a provider that sends to a server on the local machine and keeps
its waits instead of taking them, which the tests replay the recorded wire
cases through. It is no way to configure a provider.

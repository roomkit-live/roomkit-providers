# Meta Muse providers

Use one Meta Model API key for hosted models. Local Glimmer runs without a key. Set `META_API_KEY` for the examples.

| RoomKit provider | What it does |
| --- | --- |
| `Meta`, `MetaConfig` | Stream chat, read an image, call tools and set reasoning effort with Muse Ember, Spark or Wonder. |
| `MuseInference`, `MuseInferenceConfig` | Talk to a local Glimmer 1.5 deployment. |
| `MetaMedia` | Create and resume video jobs, stream answers about media and read SAM 3.1 tokens. |
| `MetaImage`, `MetaImageConfig` | Generate an image with Muse Image or edit one by passing reference images. |
| `MetaSttProvider`, `MetaSttConfig` | Transcribe a recording or live audio and attribute speech to speakers. |
| `MetaRealtimeProvider`, `MetaRealtimeConfig` | Stream microphone audio, spoken answers and both transcripts with Muse Realtime Voice. |

The chat and image types are re-exports of the existing OpenAI-compatible implementations.

## Model selection

The provider defaults remain `muse-spark-1.3` and `muse-image-1.0`.
Use [Ember 1.1](https://dev.meta.ai/docs/muse-ember) explicitly for the new
rate at all context lengths. [Meta's pricing](https://dev.meta.ai/docs/pricing-rate-limits)
lists $0.07 input, $0.002 cached input and $0.35 output per million tokens.
The retired Spark 1.2 and 1.3 Contributor IDs are excluded from discovery.

```python
import os
from roomkit_providers.llm.meta import Meta, MetaConfig
from roomkit_providers.image.meta import MetaImage, MetaImageConfig

key = os.environ["META_API_KEY"]
chat = Meta(MetaConfig(api_key=key, model="muse-ember-1.1", reasoning_effort="low"))
images = MetaImage(MetaImageConfig(api_key=key, model="muse-image-2.0"))
```

[Muse Image 2.0](https://dev.meta.ai/docs/muse-image) accepts `auto` or exact
dimensions such as `1281x721`. The ratio must be between 1:4 and 4:1. Each side
rounds up to a multiple of 16 for checking the 262,144 to 4,608,000 pixel budget.
A request accepts up to ten images and ten references. Edit by passing
`AIImagePart(url="meta-file://file-abc123")`, a public image URL or inline data.
The file must already exist in Meta's Files API. Select PNG, JPEG or WebP.
Tools, reasoning and moderation controls apply only to Image 1.0.

## Local Glimmer 1.5

Start [Muse Inference](https://dev.meta.ai/docs/muse-glimmer/muse-inference)
separately. Set `model` to the identifier from `/v1/models` if you changed it.

```python
from roomkit.providers.ai import AIContext, AIMessage
from roomkit_providers.llm.muse_inference import MuseInference, MuseInferenceConfig

async def ask():
    provider = MuseInference(MuseInferenceConfig())
    try:
        context = AIContext(messages=[AIMessage(role="user", content="Bonjour")], temperature=1.0)
        return await provider.generate(context)
    finally:
        await provider.close()
```

The default address is `http://127.0.0.1:8000/v1`. The client sends `top_p=0.95`
and `top_k=64`. Select `low` (default), `medium`, `high` or `xhigh` even with
tools. Disabling thinking maps to `low`. Enable `vision=True` only with a
vision checkpoint and supply inline image data. Structured JSON schemas are
unsupported. [Meta's settings](https://dev.meta.ai/docs/muse-glimmer/settings)
recommend temperature 1.0. The caller controls temperature.

For the [official GGUF](https://huggingface.co/meta-models/Muse-Glimmer-1.5-30B-GGUF),
the managed llama.cpp provider selects [b13656](https://github.com/ggml-org/llama.cpp/releases/tag/b13656)
when the repository or filename contains `Glimmer-1.5`. Pass `--mmproj` and the
matching projector path in `extra_args` for vision. An explicit `binary` takes
precedence. For Intel Macs this release needs a user-supplied build.

Glimmer always reasons, and a low `max_tokens` can run out before the answer
starts. Keep the default of 4096 or raise it. Keep offering tools for as long as
the conversation may need them: b13656 answers HTTP 500 when the model
calls a tool that the request no longer declares
([llama.cpp #35191](https://github.com/ggml-org/llama.cpp/pull/35191)). A tool
argument typed `["string", "null"]` can arrive as the text `"null"`
([#35590](https://github.com/ggml-org/llama.cpp/pull/35590)), so prefer an
optional argument.

## Video jobs and multimodal Responses

`MetaMedia` implements `VideoGenerationProvider` in both languages. The
interface lives in `roomkit_providers.media` and `roomkit_providers_client::video`.
[Muse Video 2](https://dev.meta.ai/docs/muse-video) accepts 4 to 30 whole seconds
at 720p, with up to 20 image, five video and five audio references. Use
`previous_video={"video_id": saved_id}` for a continuation. Check the source
clips against Meta's frame rate, dimensions and total duration limits before submission.

```python
from roomkit_providers.media import VideoRequest
from roomkit_providers.media.meta import MetaMedia, MetaMediaConfig

async def render(key, save_id, saved_id=None):
    client = MetaMedia(MetaMediaConfig(api_key=key))
    try:
        if saved_id is None:
            job = await client.create(VideoRequest(prompt="A sailboat crosses a lake"))
            saved_id = job.id
            await save_id(saved_id)
        job = await client.wait(saved_id, interval=15, timeout_s=1800)
        if job.status == "failed":
            return job.error
        return await client.download(job.id)
    finally:
        await client.close()
```

Only `create` starts a billable job. A timeout or cancellation stops local
polling. Resume with `get` or `wait` on the stored id. If the original POST
lost its reply, check the project's video list before submitting again.
Downloads require an MP4 and are bounded to 256 MiB.

Use `client.stream("Summarize", [{"file": "file-abc123"}])` for an uploaded PDF.
Each [media input](https://dev.meta.ai/docs/media-understanding) names one source.
Use `image_url`, `video_url`, `audio_url` (inline data only), `image_file`,
`video_file` or `audio_file`. For [SAM 3.1](https://dev.meta.ai/docs/sam/segmenting),
pass `model="sam-3.1"`, one concept and one image URL, video URL or video file id.
The stream preserves raw frame, box and mask tokens. Collect the deltas in order
before decoding masks. Zero matches is a successful empty stream.

## Muse Realtime Voice

[Muse Realtime Voice](https://dev.meta.ai/docs/muse-realtime-voice) handles both sides
of a spoken conversation. Keep `META_API_KEY` on the server. Meta bills for the
time the socket is open, including pauses. A session lasts up to 60 minutes.

Run either example from the workspace root. For the browser, open
<http://127.0.0.1:8787/> and select **Start conversation**. Wear headphones
so you can interrupt the model without speaker feedback.

```sh
META_REALTIME_VOICE=cedar cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example gpt_live -- --serve-meta
META_REALTIME_VOICE=cedar cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features local-audio --example gpt_live -- --local-meta
```

Both examples use voice only. Set `SYSTEM_PROMPT` to guide the conversation.
The default voice is `jade`. Use `MetaRealtimeProvider::available_voices()` with
the `RealtimeVoiceProvider` trait in scope to discover voice IDs and languages.

```rust
use roomkit_providers_meta::{MetaRealtimeConfig, MetaRealtimeProvider};
use roomkit_realtime::RealtimeVoiceChannelOptions;

let mut config = MetaRealtimeConfig::new(std::env::var("META_API_KEY")?);
config.endpointing_delay_ms = 400;
let provider = MetaRealtimeProvider::new(config)?;
let options = RealtimeVoiceChannelOptions {
    input_sample_rate: 24_000,
    output_sample_rate: 24_000,
    voice: Some("cedar".into()),
    ..Default::default()
};
```

Pass the provider and options to `RealtimeVoiceChannel`. Use mono PCM16 in
real time. The channel can resample a different transport rate. The provider
fills microphone pauses with silence. Native VAD waits 600 ms by default,
adjustable in 200 ms steps from 200 to 1,000. With local VAD, the channel
signals each turn end and the provider commits the audio. On interruption,
RoomKit clears playback and Muse trims the interrupted turn.

`preseeded_history` supplies earlier user, assistant or developer turns as
ordered role/text pairs. In `RESPONSES` mode, `responses_instructions` goes
to the hosted reasoning model. `delegation_instructions` remains separate.

Settings are fixed when connecting. Start a new session to change the voice
or tool declarations. Text injections use developer instructions. User and
assistant text is quoted, and silent injections request no reply. Image input
and image tool outputs are unsupported.

### Reasoning and tools

| Rust mode | Python setting | Who does the work |
| --- | --- | --- |
| `MetaDelegation::Disabled` | `"DISABLED"` | Default. Voice conversation without tools or external information. |
| `MetaDelegation::Client` | `"CLIENT"` | Supply a `reasoning_backend` on the channel. Set `delegation_instructions` to describe its capabilities. |
| `MetaDelegation::Responses` | `"RESPONSES"` | A hosted model, by default `muse-ember-1.1`, selects tools declared on the channel. |

In client mode RoomKit builds the request from partial transcripts. The backend
can run the channel's permitted tools. Silent progress becomes context and
spoken outputs use the original delegation ID. When channel tools are present,
RoomKit Python can warn that Muse cannot call tools directly. In this mode
the backend makes those calls through the channel's permission checks.

In hosted mode the provider
returns tool outputs in call order and continues once the whole step has
finished. The key needs access to `responses_model`. Hosted reasoning and
optional `web_search` are billed separately.

See the [Python guide](../../guide/python.md#muse-realtime-voice) for a shop
hours example in both modes.

## Chat, vision and images

Run these from the workspace root. The image example writes PNG bytes to stdout. An optional reference PNG turns generation into an edit.

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked -q --example muse_image -- "Draw a blue circle" > circle.png
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked -q --example muse_image -- "Make it orange" circle.png > orange.png
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked -q --example muse_chat -- "What color is the circle?" orange.png
```

For a microphone conversation, export `META_API_KEY` for recognition and chat and `ELEVENLABS_API_KEY` for the default speech synthesis.

```sh
STT_PROVIDER=meta LLM_PROVIDER=meta VOICE_VAD=provider TTS_PROVIDER=elevenlabs \
  cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features webrtc-aec --example voice_channel -- --profile
```

The conversation defaults to Muse Ember with minimal reasoning effort. Optionally set `VOICE_REASONING_PROVIDER=meta` for a separate Muse Spark specialist with medium effort, an 8,192-token output limit shared by reasoning and the answer, and the weather tool. `LLM_MODEL` and `VOICE_REASONING_MODEL` select their models independently.

## Speech recognition

`MetaSttProvider` implements RoomKit's `SttProvider` for the Meta Model API.
The default model is `muse-voice-transcribe-1.0`. Live audio uses the realtime
WebSocket. Finished clips use the WAV upload endpoint. In Python, import
`MetaSttConfig` and `MetaSttProvider` from `roomkit_providers.stt.meta`.
Set `language_bias=["French"]` and choose `ENDPOINTING`, `PUSH_TO_TALK` or
`DIARIZATION`. Pass an `AudioChunk` to `transcribe` or an asynchronous
iterator of chunks to `transcribe_stream`. Call `await provider.close()` after use.

In Python, construct `MetaSttConfig(api_key=key, mode="DIARIZATION")`.
Use `MetaSttConfig.supported_languages()` to check language hints. Timeouts are positive
whole seconds. A completed turn sets `is_speech_end`. The connection stays
open for the next turn in endpointing and diarization modes. If the audio
source raises, the stream drains accepted audio before reporting the source
error. Cancelling the stream releases the microphone.

For a saved clip, `transcribe` also accepts an `AudioFrame` containing
integer PCM (8, 16 or 32 bits) or an `AudioContent` with an inline WAV data
URI. The provider converts stereo to mono and resamples rates other than
16 or 24 kHz to 24 kHz. It rejects remote audio URLs.

Catch `STTError` from `roomkit_providers.stt` to inspect `status_code`, `code`,
`error_type` and `retryable`. Service messages and oversized or malformed
identifiers are omitted. For example, HTTP 429 allows a retry and HTTP 401
requires new credentials.

## Try two speakers on one microphone

Export `META_API_KEY`, then run the headset example from the repository root.

```sh
LANGUAGE_BIAS=French cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features local-audio --example voice_channel -- --diarization
```

Take turns speaking into the same microphone. The example prints the room's
speaker name and transcript for each turn. While someone is talking, the terminal
shows a provisional caption on stderr. Only the final appears on stdout with a
speaker name. Add `--profile` immediately after `--diarization` to timestamp
speech start notifications, cumulative partials and final turns from the room. It needs no voice enrollment, LLM,
or TTS. To replay a recording, append its mono PCM16 WAV path to the command.

## RoomKit integration

```rust
let mut config = MetaSttConfig::new(api_key);
config.mode = MetaSttMode::Diarization;
config.language_bias = vec!["French".into()];
let provider = MetaSttProvider::new(config)?;
```

Attach the provider to a continuous `VoiceChannel`. Meta assigns speaker labels
within one stream. After a reconnect, RoomKit starts a new epoch. The first
speaker can therefore be called `Speaker A` in one connection and `Speaker A#1`
in the next. With the full headset assistant, select `STT_PROVIDER=meta` and
`VOICE_VAD=provider`. Set `VOICE_TRACE_TEXT=1` and use `--profile` to see the words.

The provider also supports `Endpointing` for continuous transcription and
`PushToTalk` for externally delimited utterances. Use Meta's language names
for hints. Segment timestamps are milliseconds from the start of the stream.

The WebSocket handshake carries the bearer token in its first frame. For wire diagnostics with a global trace subscriber, set `tungstenite=info` to keep frame contents out of logs.

[Meta realtime API](https://dev.meta.ai/docs/api-reference/voice/realtime)

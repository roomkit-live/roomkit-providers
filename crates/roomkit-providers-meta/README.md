# Meta Muse providers

Use one Meta Model API key for conversation, image generation and editing, speech recognition and speech-to-speech calls. Set `META_API_KEY` for the examples.

| RoomKit provider | What it does |
| --- | --- |
| `Meta`, `MetaConfig` | Stream chat, read an image, call tools and set reasoning effort with Muse Ember, Spark or Wonder. |
| `MetaImage`, `MetaImageConfig` | Generate an image with Muse Image or edit one by passing reference images. |
| `MetaSttProvider`, `MetaSttConfig` | Transcribe a recording or live audio and attribute speech to speakers. |
| `MetaRealtimeProvider`, `MetaRealtimeConfig` | Stream microphone audio, spoken answers and both transcripts with Muse Realtime Voice. |

The chat and image types are re-exports of the existing OpenAI-compatible implementations.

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
WebSocket. Finished clips use the WAV upload endpoint.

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

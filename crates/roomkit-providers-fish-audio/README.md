# Fish Audio Realtime

Use the hosted `realtime-1-mini` model as a speech-to-speech provider for
RoomKit's `RealtimeVoiceChannel`. Rust and Python share the same WebSocket
client. Each caller gets a separate Fish conversation.

## Try a call

Set `FISH_API_KEY` on the server with the `realtime:write` scope. The
[Fish Audio Realtime API](https://docs.fish.audio/api-reference/endpoint/websocket/realtime)
bills connected time including silence. Hang up when finished.

Run the browser example from the repository root.

```sh
FISH_LANGUAGE=fr-CA cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example gpt_live -- --serve-fish
```

Open <http://127.0.0.1:8788/>, put on headphones and select **Start conversation**.
The browser connects to RoomKit over WebSocket or WebRTC. RoomKit keeps the
key server-side and sends microphone audio to Fish. Select **Hang up** to
close the session.

To try a tool call, use the Rust headset example with the local audio devices.

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features local-audio --example realtime_voice_local_fish_audio
```

Ask about order 1042 or 0073. RoomKit looks up the order in a demo table.
Press Ctrl+C to hang up. Both Rust examples accept `FISH_LANGUAGE`,
`FISH_VOICE_ID` and `SYSTEM_PROMPT`. The
[Python headset example](https://github.com/roomkit-live/roomkit-examples/blob/main/python/realtime/providers/fish_realtime.py) also demonstrates a tool call.

## Add a provider

```rust
use roomkit_providers_fish_audio::{FishAudioRealtimeConfig, FishAudioRealtimeProvider};
use std::sync::Arc;

let mut config = FishAudioRealtimeConfig::new(std::env::var("FISH_API_KEY")?);
config.language = Some("fr-CA".into());
let provider = Arc::new(FishAudioRealtimeProvider::new(config)?);
```

Pass `provider` as the second argument to `RealtimeVoiceChannel::new`.
See the [Rust example](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/voice/gpt_live/order_conversation.rs)
for channel registration and teardown. In Python, use the
[package built from this checkout](../../guide/python.md#fish-audio-realtime).

The default endpoint is `wss://api.fish.audio/v1/realtime`. Set `model`
separately from `base_url`. Keep credentials out of URLs. Plain WebSockets
are allowed only on loopback. Diagnostics redact keys of at least eight
characters in literal, quoted and URL-encoded forms. Shorter keys, fragments
and arbitrary transformations may remain visible.

## Audio and turns

- Stream mono PCM16 little-endian in real time, including silence. Use
  20–100 ms frames. RoomKit defaults to 16 kHz input and 24 kHz output.
  Fish accepts rates from 8 to 48 kHz.
- Leave the channel voice unset for the service default or pass a Fish
  voice ID of 32 lowercase hexadecimal characters.
- Semantic voice activity detection is enabled by default. Keep sending
  microphone audio during playback. Fish signals speech start so RoomKit
  can clear buffered playback. The provider reports `full_duplex=false`
  to enable RoomKit's turn handling. Cancelled replies do not publish a
  final assistant transcript because it can include unheard words.
- With `server_vad=false`, call `send_activity_end` after the user's
  audio to commit it and request a reply.
- Supply RoomKit function tools with a name, description and parameter
  schema. Fish resumes automatically when RoomKit returns the results.
  Text injection, cancellation and in-place session updates are supported.
  The provider ignores temperature and does not support images or resumption
  after disconnect.

## Session options

Set these fields in Rust's `ConnectOptions.provider_config` or pass
`metadata={"provider_config": {"transcription_language": "fr"}}` to
`channel.start_session` in Python. A spoken language and a transcription
language can differ.

| Field | Meaning |
| --- | --- |
| `language` | Spoken language such as `fr-CA` or `auto`. Overrides the provider setting. |
| `transcription` | Enable input transcripts, on by default. |
| `transcription_language` | Optional two-letter input language code such as `fr`. |
| `eagerness` | Semantic VAD timing, one of `auto` (default), `low`, `medium`, `high`. |
| `thinking` | Optional boolean to control model thinking. |
| `audio_lead_ms` | Audio scheduling lead in milliseconds from 0 to 500. |
| `no_backchannel` | Disable short acknowledgments when true. Set only at connection time. |

Use `reconfigure` to change instructions, tools, voice or supported session
options. It waits for Fish to acknowledge the change. If no acknowledgment
arrives within 15 seconds, RoomKit closes the connection.

## Offline checks

The Rust tests and [Python channel tests](../../tests/python/test_fish_realtime.py)
run against loopback WebSockets without credentials or audio devices.

```sh
cargo test --locked -p roomkit-providers-fish-audio
python -m pytest tests/python/test_fish_realtime.py
```

## Local servers

Use `FishAudioRealtimeConfig::local(8795)` with the
[reference server](https://github.com/fishaudio/fish-realtime/tree/main/realtime).
Set both PCM rates to 24000 and enable automatic turns. The server chooses
the voice and handles turn detection. This mode accepts only loopback and
sends no credentials. Caller transcription and manual commits are unavailable.

To use just the turn detector, call `atd::FishAtd::connect(9300).await` once
per call. Send continuous 16 kHz mono PCM16 via `audio`, including silence,
and mark actual assistant playback with `playing`. Run `next_tick` concurrently.
Only `TurnEnd` releases a response. Use `Tick::decision()` for a RoomKit
turn decision and `Tick::events` to handle speculative work and interruptions.
Call `close` when done. See the [Python example](../../guide/voice-updates.md#local-fish-audio).

# roomkit-providers-elevenlabs

The ElevenLabs text-to-speech provider for RoomKit. `ElevenLabsTtsProvider`
implements `TtsProvider`. Give it a complete sentence and use `synthesize`
for an audio clip or `synthesize_stream` to play audio as it arrives.

```rust
use roomkit::{ChannelError, model::AudioContent, voice::TtsProvider};
use roomkit_providers_elevenlabs::{ElevenLabsConfig, ElevenLabsTtsProvider};

async fn speak(text: &str) -> Result<AudioContent, ChannelError> {
    let config = ElevenLabsConfig::new(std::env::var("ELEVENLABS_API_KEY")?);
    let provider = ElevenLabsTtsProvider::new(config)?;
    provider.synthesize(text, None).await
}
```

## Models and voices

`ElevenLabsConfig::new` selects **Eleven v4 Turbo** (`eleven_v4_turbo`) for
low-latency speech, voice ID `21m00Tcm4TlvDq8ikWAM`, and MP3 at 44.1 kHz
and 128 kbps. Set `config.model_id` to `eleven_v4` for expressive narration
or to `eleven_multilingual_v2` to reproduce the previous default.
[ElevenLabs model guide](https://elevenlabs.io/docs/overview/models)

Pass `Some(voice_id)` to override the voice for one call. Use
`ElevenLabsTtsProvider::available_voices()` for the offline catalog or
`provider.list_voices(language, gender, query)` for the account's voices.
A stream can use a `TtsContext` to continue from a previous turn. Call
`release_context` when the session ends.

## Stream text from a model

Set `config.stream_input = true` and pass the model’s text stream to
`synthesize_stream_input(text_stream, voice, None)`. The v4 models use the
Text to Dialogue WebSocket. The multilingual, Flash and Turbo v2 families
use the Text to Speech WebSocket. Each response has one connection. Dropping
the audio stream closes it. Check `supports_streaming_input()` when choosing
a model at runtime. The [local voice agent](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/voice/voice_local_agent/main.rs)
shows the microphone-to-speaker path.

## Speaker example

Export `ELEVENLABS_API_KEY`, install FFmpeg's `ffplay`, and run the
[speaker example](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/voice/tts_elevenlabs_speaker/main.rs) from the repository root.

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example tts_elevenlabs_speaker -- "Hello, this is RoomKit."
```

Set `ELEVENLABS_MODEL_ID` or `ELEVENLABS_VOICE_ID` to compare models or
voices with the same sentence. The example streams mono PCM16 at 16 kHz.
Pass `--check` to exercise the stream on a local server without a key or
speaker. To save the raw samples, redirect standard output:

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example tts_elevenlabs_speaker -- --stdout "Hello" > speech.pcm
```

## Agent voice checks and media jobs

Use `ElevenLabsTtsProvider::execute` with an explicit `ElevenLabsOperation`.
`VoiceChecks` patches only the requested flags on an agent. A flag reports
a possible human or synthetic voice. It does not authenticate a caller or
reject a call. Use `Design` for v4 previews and `SaveVoice` for a selected
preview. Use `Dub` or `Lipsync` with HTTPS sources and then `DubbingStatus`
or `LipsyncStatus` to read progress. Each call returns the response JSON.
See [Python usage](../../guide/voice-updates.md#elevenlabs).

## Voice agents

`ElevenLabsRealtimeProvider` implements `roomkit_realtime::RealtimeVoiceProvider`.
Create it with `ElevenLabsRealtimeProvider::new` and a `ElevenLabsRealtimeConfig`.
Pass the API key and agent ID to the config constructor. Use 16000 Hz mono PCM16 for both directions. Set `requires_auth` to fetch a signed URL before the session.
See the [Python setup](../../guide/python.md#deepgram-voice-agent-and-elevenlabs-agents)
for the matching Python API.

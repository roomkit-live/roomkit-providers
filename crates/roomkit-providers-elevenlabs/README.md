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

## Speaker example

Export `ELEVENLABS_API_KEY`, install FFmpeg's `ffplay`, and run the
[speaker example](examples/tts_elevenlabs_speaker/main.rs) from the repository root.

```sh
cargo run --locked -p roomkit-providers-elevenlabs --example tts_elevenlabs_speaker -- "Hello, this is RoomKit."
```

Set `ELEVENLABS_MODEL_ID` or `ELEVENLABS_VOICE_ID` to compare models or
voices with the same sentence. The example streams mono PCM16 at 16 kHz.
Pass `--check` to exercise the stream on a local server without a key or
speaker. To save the raw samples, redirect standard output:

```sh
cargo run --locked -p roomkit-providers-elevenlabs --example tts_elevenlabs_speaker -- --stdout "Hello" > speech.pcm
```

# Inworld speech recognition

`InworldSTTProvider` implements RoomKit's `SttProvider`. Supply the encoded
credential from the portal as-is. The client adds the Basic scheme.

```rust
use roomkit_providers_inworld::{InworldSTTConfig, InworldSTTProvider};

let mut config = InworldSTTConfig::new(std::env::var("INWORLD_API_KEY")?);
config.prompts.push("RoomKit".into());
let recognizer = InworldSTTProvider::new(config)?;
```

Use `transcribe` for one PCM16 clip up to 16 MiB. Use `transcribe_stream`
for live mono PCM16 at a constant sample rate. A stream can contain several
turns. A pause alone does not commit text. The recognizer waits for the
final transcription, then marks speech end. Finishing input sends
`closeStream` and drains the remaining results. Drop the stream to cancel.

See the [WebSocket protocol](https://docs.inworld.ai/api-reference/sttAPI/speechtotext/transcribe-stream-websocket)
and [Python example](../../guide/voice-updates.md#speech-recognition).

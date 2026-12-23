# Rime speech recognition

Use one WebSocket per utterance. RoomKit can end the input at a local VAD
boundary. A final audio chunk or the end of the input stream also works.
Show each hypothesis in place of the previous one. Only the server's
`done` event supplies the final transcript.

```rust
use roomkit_providers_rime::{RimeSTTConfig, RimeSTTProvider};

let mut config = RimeSTTConfig::new(std::env::var("RIME_API_KEY")?);
config.language = "fr-CA".into();
let stt = RimeSTTProvider::new(config)?;
```

```python
import os
from roomkit_providers.stt.rime import RimeSTTConfig, RimeSTTProvider

stt = RimeSTTProvider(RimeSTTConfig(api_key=os.environ["RIME_API_KEY"], language="auto"))
```

The default is written English. Set a language per recording to override the
default for that call only. Use `auto` for detection. The reported language
comes from the final response. [Rime's recognition settings](https://docs.rime.ai/docs/stt/recognition)
list the supported languages and modes.

Pass PCM16 chunks or frames, mono or stereo, or an inline PCM16 WAV data
URI for one-shot transcription. The provider converts to 16 kHz mono. Remote
recording URLs are refused. The [streaming API](https://docs.rime.ai/api-reference/stt/websockets)
limits an utterance to 120 seconds and 16 MiB of converted audio.
Closing a provider cancels its active streams. An input error discards the
incomplete turn. Applications can inspect `RimeSTTError.kind` in Rust and
`STTError.error_type` in Python and log the optional `request_id`.

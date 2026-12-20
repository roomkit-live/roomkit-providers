# Soniox Omnio

`SonioxOmnioProvider` implements RoomKit's `RealtimeVoiceProvider`. Provide a
project key on the server. Each connection creates one interaction. The default
model is `omnio-v1`, the default voice is Maya and both directions use mono PCM16.

```rust
use roomkit_providers_soniox::{SonioxOmnioConfig, SonioxOmnioProvider};

let config = SonioxOmnioConfig::new(std::env::var("SONIOX_API_KEY")?);
let provider = SonioxOmnioProvider::new(config)?;
```

Pass the system prompt, voice, functions and rates at connection time. Use
automatic turns. Optional provider settings include `initial_state`, `history`,
`opening`, `language_hints` and `initial_language`. Use `inject_text` for
typed input, `user_event` for clicks and `set_state` for a named text value.
Use `None` to clear the value. The application chooses what to share.

The provider queues playback reports in output order. It estimates progress
from received samples and elapsed time, so device latency and downstream
buffering can affect the estimate. A cancelled turn commits only the text
reported by `agent_output_heard`. Disconnect sends `stop`. Reconnecting
starts a new interaction.

See the [interaction protocol](https://docs.soniox.com/api-reference/interactions/websocket-api)
and [Python example](../../guide/voice-updates.md#soniox-omnio).

# PersonaPlex

Use a self-hosted PersonaPlex server with the realtime voice channel.

```rust
use roomkit_providers_personaplex::{PersonaPlexConfig, PersonaPlexRealtimeProvider};

let provider = PersonaPlexRealtimeProvider::new(PersonaPlexConfig {
    server_url: std::env::var("PERSONAPLEX_URL")?,
    ..PersonaPlexConfig::default()
})?;
```

The default voice is `NATF2.pt`. Set the voice and prompt when opening a
call. Changing the prompt requires a new connection. The server accepts
speech and controls only. A negative seed omits the query parameter.

Send mono PCM16 at 16 or 24 kHz and play the response at 24 kHz. Each
connection has its own Ogg Opus codec. Audio continues through silence.
After a second without speech or caption tokens the client finalizes the
caption and closes the response. Adjust `response_end_timeout` in seconds.

Use TLS outside loopback. The server receives the prompt in the URL, so
omit query strings from access logs.

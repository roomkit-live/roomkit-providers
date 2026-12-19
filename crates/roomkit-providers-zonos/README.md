# ZONOS3 Mini speech for RoomKit

Run [ZONOS3 Mini](https://github.com/Zyphra/ZONOS3-Mini) separately. The provider
connects to the same v2 server as [Voice Studio](http://127.0.0.1:1919/studio).
The default server root is `http://127.0.0.1:1919`. For another machine use
HTTPS. Omit the `/v2` suffix. Set `access_token` if the server requires one.

## Python

```python
import asyncio

from roomkit_providers.tts.zonos import ZonosTTSConfig, ZonosTTSProvider


async def main():
    tts = ZonosTTSProvider(ZonosTTSConfig(language="fr-FR", speaker_mode="embedding"))
    try:
        voices = await tts.list_voices(query="Gaspard")
        if not voices:
            raise SystemExit("Start the server with its default voices.")
        clip = await tts.synthesize("Bonjour, comment allez-vous ?", voice=voices[0].id)
        print(voices[0].name, clip.duration_seconds)
    finally:
        await tts.close()


asyncio.run(main())
```

## Rust

```rust
use roomkit::{ChannelError, voice::TtsProvider};
use roomkit_providers_zonos::{SpeakerMode, ZonosTtsConfig, ZonosTtsProvider};

async fn speak() -> Result<(), ChannelError> {
    let tts = ZonosTtsProvider::new(ZonosTtsConfig {
        language: "fr-FR".into(),
        speaker_mode: Some(SpeakerMode::Embedding),
        ..Default::default()
    })?;
    let voices = tts.list_voices(None, None, Some("Gaspard")).await?;
    let voice = voices.first().ok_or("missing Gaspard preset")?;
    let clip = tts.synthesize("Bonjour, comment allez-vous ?", Some(&voice.id)).await?;
    assert_eq!(clip.mime_type, "audio/wav");
    Ok(())
}
```

## Voices and delivery

- `list_voices` queries `GET /v2/speakers`. Pass the returned ID as the
  configuration's `voice` or override it per call. The label is for display.
  Preset filenames supply language and gender when present. Session filenames
  stay private. The text language is independent of the selected voice.
- To reuse a speaker you added in Voice Studio, set `session_id` to your own
  Studio session ID. The server scopes those IDs to `X-TTS-Session-ID`.
  Treat that value as a secret. This client only selects existing speakers.
  It does not upload audio or register voices.
- Choose `embedding` or `reference` according to the speaker's `speaker_modes`
  attribute. The latter requires reference codes or server-side encoding.
  Leave `speaking_rate_bucket` and `silence_prefill_frames` unset to use the
  server defaults. A forced speaking rate can truncate the last syllable.
  For repeatable comparisons use a fixed seed such as `seed=42`.
- The language defaults to `en-US`. Use ZONOS3 codes or the corresponding
  locales such as `fr-FR`, `pt-BR`, `en-GB` and `en-US`. The short forms
  `fr`, `pt`, `en` and `zh` select `fr_fr`, `pt_br`, `en_us` and `cmn`.
- RoomKit's automatic mode forwards each approved sentence to
  `POST /v2/generate`. The server accepts complete text per request.
  The provider converts little-endian float32 audio to mono PCM16 at 44.1 kHz
  as it arrives. Closing the stream cancels the HTTP response. A successful
  stream ends with one final marker. `synthesize` collects a WAV data URL
  with a 32 MiB limit on buffered PCM. `warmup` checks server health.

Run `cargo test --locked -p roomkit-providers-zonos` for local HTTP tests.
To exercise a live server with the Python package installed, run
`ZONOS3_TEST_URL=http://127.0.0.1:1919 python -m unittest discover -s tests/python -p test_zonos.py`
from the repository root.

# Phonon speech synthesis

`PhononTtsProvider` runs Gradium's [ptts 0.9](https://github.com/gradium-ai/xn-ptts/tree/v0.9.0)
on the CPU. The Python class uses the same Rust implementation through the
shared `roomkit_providers` extension. Both accept a complete sentence or an
incremental text stream. Output is a WAV clip or mono PCM16LE frames at 24 kHz.

## Voice channels

Pass the provider directly as `tts`. In automatic mode RoomKit calls
`synthesize_stream` once for each approved sentence. It forwards audio
immediately and holds the final marker until the reply ends. Rust and
Python advertise `supports_sentence_synthesis`. Set `TtsMode::Batch` in
Rust or `tts_mode="batch"` in Python to wait for the full reply.

Direct token streams still use `synthesize_stream_input`. On older Python
RoomKit versions without `TTSMode`, the bridge advertises this entry point
so existing voice channels keep streaming.

## Prepare local files

Download the model once in RoomKit Assistant under **Models & components →
Local models → Speech & voices**. To cache a catalog voice, select Phonon in
**Conversation → Voice setup → Voice Channel → Speak** and preview the voice.
Alternatively pass a local checkpoint directory containing `config.json`,
`tokenizer.json`, `model.q8.gguf` and the checkpoint's `default-voice.safetensors`
when supplied. No account or network connection is used during synthesis.
The wheel contains the runtime. Model and speaker files stay outside the package.

| Cached model | Language | Voices | Weights |
| --- | --- | --- | --- |
| [phonon-40m-fr](https://huggingface.co/gradium/phonon-40m-fr) | fr | Default, catalog, Studio | CC BY-NC 4.0 |
| [phonon-13.3m-en](https://huggingface.co/gradium/phonon-13.3m-en) | en | Default, catalog, Studio | CC BY-NC 4.0 |
| [phonon-6.8m-en](https://huggingface.co/gradium/phonon-6.8m-en) | en | Default, catalog, Studio | CC BY-NC 4.0 |
| [phonon-4.5m-en-9voices](https://huggingface.co/gradium/phonon-4.5m-en-9voices) | en | Nine embedded voices | CC BY-NC 4.0 |
| [phonon-31m-en](https://huggingface.co/gradium/phonon-31m-en) | en | Default, catalog, Studio | Apache 2.0 |

Review [Gradium's model terms](https://github.com/gradium-ai/xn-ptts#model-setup)
before downloading. CC BY-NC 4.0 weights are for noncommercial use.

The short names resolve the revisions pinned in [config.rs](src/config.rs)
in the Hugging Face cache. `phonon-13m-en` also selects the 13.3M revision.
Set `HF_HUB_CACHE` for a custom cache or pass a directory for another revision.
Set the language explicitly so numbers and dates use the intended pronunciation.
The provider defaults to English 31M. The French voice channel example defaults to French 40M.

## Try the voice without a microphone

Run from the root of this repository. Choose a new filename on each run.

```sh
TTS_PROVIDER=phonon TTS_VOICE=Noémie \
  cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --release --features local-audio --example voice_channel -- --sample-local-tts noemie.wav
```

Omit `TTS_VOICE` to use the model default. For English, try
`TTS_MODEL=phonon-4.5m-en-9voices TTS_VOICE=Harper`. To specify a directory,
use `TTS_MODEL_DIR` and `TTS_LANGUAGE`. For live conversation, use the same
variables with the [voice channel](../../README.md) and configure the STT and LLM.

## Rust

```rust
use roomkit::voice::TtsProvider;
use roomkit_providers_phonon::{PhononTtsConfig, PhononTtsProvider};

let mut config = PhononTtsConfig::new("phonon-40m-fr", "fr");
config.voice = Some("Noémie".into());
let tts = PhononTtsProvider::new(config)?;
tts.warmup().await?;
let clip = tts.synthesize("Le train part à 14 h 30.", None).await?;
tts.close().await?;
```

To use a Studio export, insert a name and a local file path into `config.voices`.
Select that name as the default or override it per utterance. The 4.5M model
accepts Tilly, Reuben, Sterling, Russell, Toby, Harper, Marlowe, Brooklyn and Freya.

## Python

Install `roomkit-providers==0.4.0` with pip on CPython 3.12 or later.
To build from source, use `make python-wheel PYTHON=python3.12`.
The constructor also accepts RoomKit's own `PhononTTSConfig`.

```python
import asyncio
import base64
from pathlib import Path

from roomkit_providers.tts.phonon import PhononTTSConfig, PhononTTSProvider


async def main():
    tts = PhononTTSProvider(PhononTTSConfig(model="phonon-40m-fr", language="fr"))
    try:
        clip = await tts.synthesize("Le train part à 14 h 30.")
        with Path("train.wav").open("xb") as output:
            output.write(base64.b64decode(clip.url.split(",", 1)[1]))
    finally:
        await tts.close()


asyncio.run(main())
```

`list_voices()` returns local voices. Use `synthesize_stream()` for complete
text or `synthesize_stream_input()` for an async iterator of deltas. Each
successful stream ends in an empty final frame. Drop the Rust stream or call
`aclose()` on the Python iterator to interrupt playback. `close()` releases
the model for the next load.

## Verify with a cached French model

```sh
cargo test --locked --release -p roomkit-providers-phonon -- --include-ignored
PHONON_FR_TEST_DIR=phonon-40m-fr python -m pytest -q tests/python/test_phonon.py
```

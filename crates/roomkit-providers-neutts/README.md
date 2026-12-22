# NeuTTS Mini speech synthesis

`NeuTtsProvider` runs Neuphonic's
[NeuTTS Mini 1](https://github.com/neuphonic/neutts) on this machine, in
nine languages. The Python class uses the same Rust implementation through
the shared `roomkit_providers` extension. Both accept a complete text or an
incremental text stream. Output is a WAV clip or mono PCM16LE frames at 24 kHz.

RoomKit has a provider of the same name for the earlier NeuTTS Nano and Air
models, which need PyTorch and which this library cannot open. The import
chooses between them, and each has its own configuration:

| Models | Import |
| --- | --- |
| NeuTTS Mini 1 | `from roomkit_providers.tts.neutts import NeuTTSProvider` |
| NeuTTS Nano and Air | `from roomkit.voice.tts.neutts import NeuTTSProvider` |

## License

Neuphonic's library and model are under the
[NeuTTS Open License](https://github.com/neuphonic/neutts/blob/main/LICENSE),
which is not an open source license. Since version 1.1, dated 22 December
2026, it does not cover commercial use by an entity with annual revenue of
1 million US dollars or more. Review it before you ship.

Neither file is part of this repository or of its wheel. The provider opens
the library where you installed it.

## Prepare local files

1. Install Neuphonic's package, which holds the library and its 22 voices.

   ```sh
   pip install "neutts>=2,<3"
   ```

2. Accept the terms on the [model's page](https://huggingface.co/neuphonic/neutts-mini-1),
   then download the pinned revision with your account.

   ```sh
   hf download neuphonic/neutts-mini-1 --exclude "japanese/*" \
     --revision 0d00c58515ae2063ef41a9781a64005a0bab6ed0
   ```

   Leave out `--exclude` to speak Japanese. The model alone is 80 MB. The
   rest is for the Neural Engine of Apple silicon and for making voices.

The provider finds this revision in the Hugging Face cache. Set
`HF_HUB_CACHE` for a custom cache, or `model` for a folder of your own. On
Apple silicon the first load writes about 80 MB of rearranged weights beside
the model files. No network connection is used.

`library` takes the folder of the installed package, or a `libneutts` you
built from [its source](https://github.com/neuphonic/neutts/tree/main/runtime#build)
with `NEUTTS_SHARED=ON` and the folder `neutts-data` beside it. It must be a
2.x version. This code runs in your process, so name a copy you trust.

Neuphonic's library reports its use once a day unless told not to. The
provider always turns that report off.

## Rust

```rust
use roomkit::voice::TtsProvider;
use roomkit_providers_neutts::{NeuTtsConfig, NeuTtsProvider};

let mut config = NeuTtsConfig::new("/path/to/site-packages/neutts", "fr");
config.voice = Some("louis".into());
let tts = NeuTtsProvider::new(config)?;
tts.warmup().await?;
let clip = tts.synthesize("Le train part à 14 h 30.", None).await?;
tts.close().await?;
```

## Python

`find_spec` gives the folder of the installed `neutts` package without
importing it.

```python
import asyncio
import base64
from importlib.util import find_spec
from pathlib import Path

from roomkit_providers.tts.neutts import NeuTTSConfig, NeuTTSProvider

LIBRARY = find_spec("neutts").submodule_search_locations[0]


async def main():
    tts = NeuTTSProvider(
        NeuTTSConfig(library=LIBRARY, language="fr", voice="louis")
    )
    try:
        clip = await tts.synthesize("Le train part à 14 h 30.")
        with Path("train.wav").open("xb") as output:
            output.write(base64.b64decode(clip.url.split(",", 1)[1]))
    finally:
        await tts.close()


asyncio.run(main())
```

## Languages and voices

Set `language` to `en`, `fr`, `de`, `es`, `pt`, `it`, `ko`, `zh` or `ja`. A
region is accepted. Only `en-GB` changes how numbers and dates are read.
`list_voices()` returns the package's voices. Without `voice`, the first one
of the language speaks. In French that is `camille`, then `chloe` and `louis`.

To use a voice of your own, make an `.mtv` file with `NeuTTSMini.add_voice(...,
save_as="own/reception.mtv")` from Neuphonic's package. Beside it, write a
`voices.json` with the exact transcript of the recording, then set `voices`
to that folder. A voice named as one of the package takes its place. Only
clone a voice you have the right to use.

```json
{"reception": {"language": "fr", "transcript": "Bonjour, je vous écoute."}}
```

## In a voice channel

Pass the provider as `tts`. In automatic mode RoomKit calls
`synthesize_stream` once for each approved sentence and forwards the audio
as it is made. Dropping the Rust stream or calling `aclose()` on the Python
iterator stops the synthesis at its next block.

- One call to the model speaks at most 30 seconds. Longer text is split at
  its sentences. If a passage still reaches the limit, the stream ends in an
  error instead of losing words silently.
- A provider and its clones share one model and speak one passage at a time.
  Create another provider to speak in parallel.
- On an M2 or later, `neural_engine="background"` speaks on the CPU until
  the Neural Engine is ready. `"wait"` loads it during `warmup()`, which
  takes several seconds the first time. `"off"` uses the CPU only.
- Each passage draws a new seed. Set `seed` for repeatable audio.
- The library's word timings have no place in RoomKit's audio frames yet, so
  they are not exposed.

## Verify with the model

The tests build a stand-in for the library with `cc` and need neither
Neuphonic's package nor the model. To add the real ones:

```sh
export NEUTTS_LIBRARY=/path/to/site-packages/neutts
cargo test --locked --release -p roomkit-providers-neutts -- --include-ignored
python -m unittest discover -s tests/python -p test_neutts.py
```

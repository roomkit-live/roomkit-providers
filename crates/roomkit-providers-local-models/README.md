# roomkit-providers-local-models

Download model files once, then run speech recognition, synthesis and audio
processing offline. The Python package `roomkit_providers.local_models`
and the Rust CLI share this catalogue, the installer and the cache. Each file
has a pinned HTTPS URL and SHA-256 digest.

## From a terminal

```sh
cargo run --release --locked -p roomkit-providers-local-models -- list
cargo run --release --locked -p roomkit-providers-local-models -- download ten-vad smart-turn-v3.2-cpu
```

`path NAME` prints the directory of a downloaded model. `list --kind sherpa-onnx-stt` keeps one kind of model.

Python uses the same names and subcommands.

```sh
python -m roomkit_providers.local_models list --kind tinyasr
python -m roomkit_providers.local_models download ten-vad
python -m roomkit_providers.local_models path ten-vad
```

See [local models in Python](../../guide/python.md#local-model-files) for
configuration and custom downloads.

## From a program

```rust
use roomkit_providers_local_models::{download_local_model, find_local_model, local_model_config};

let model = find_local_model("zipformer-fr-kroko-2025-08-06", None)?;
download_local_model(model, None).await?; // Does nothing once the files are there.

let config = local_model_config("zipformer-fr-kroko-2025-08-06", "sherpa-onnx-stt", None)?;
let provider = SherpaOnnxSttProvider::new(SherpaOnnxSttConfig::kroko_fr()?, &config.directory)?;
```

Only `download_local_model` uses the network. It goes through the proxy `HTTPS_PROXY` names. `local_model_config` fails when the model is missing and names the command that downloads it.

Models live in `$ROOMKIT_MODELS_DIR`, else in `$XDG_CACHE_HOME/roomkit/models`, else in `~/.cache/roomkit/models`. RoomKit's Python uses the same directory: a model downloaded from one is found by the other.

The weights belong to their authors, under their own terms. Some are for noncommercial use, such as the Kroko exports. Read a model's terms before you use or distribute it.

Maintain the shared entries in `catalog/models.json` and additional engines
such as [Nearfield](../roomkit-providers-nearfield/README.md) and
[TinyASR](../roomkit-providers-tinyasr/README.md) in `catalog/native.json`.
Both files ship in the binding. Run `cargo test -p roomkit-providers-local-models`
and the [Python cache tests](../../tests/python/pipeline/test_local_models.py)
after updating a pin. A cache entry stays valid until its file digests change.

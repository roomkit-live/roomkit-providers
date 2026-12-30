# roomkit-providers-local-models

Download the models the local speech providers run once, while online, then use them with no network. The catalogue holds the models of RoomKit's Python (`roomkit.local_models`): recognizers and synthesizers of sherpa-onnx, voice activity detection, noise suppression and Smart Turn. It adds the models only the Rust providers run, such as [Nearfield](../roomkit-providers-nearfield/README.md) and [TinyASR](../roomkit-providers-tinyasr/README.md). Each file is pinned to its URL and SHA-256.

## From a terminal

```sh
cargo run --release --locked -p roomkit-providers-local-models -- list
cargo run --release --locked -p roomkit-providers-local-models -- download ten-vad smart-turn-v3.2-cpu
```

`path NAME` prints the directory of a downloaded model. `list --kind sherpa-onnx-stt` keeps one kind of model.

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

`make python-local-models-catalogue` rewrites `catalog/models.json` from RoomKit's Python. The models only Rust runs are in `catalog/native.json`, kept by hand.

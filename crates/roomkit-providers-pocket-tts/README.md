# roomkit-providers-pocket-tts

Kyutai Pocket TTS produces mono PCM16 at 24 kHz from an in-memory model on the CPU. A voice is selected by name. The provider reads the ONNX graphs and reference WAVs named in the export's `pocket.json` and runs inference in the Rust process with sherpa-onnx. The French INT8 export includes Estelle and Fabien. [French export and voice attribution](https://huggingface.co/Duf-1/pocket-tts-sherpa-onnx) · [Original Pocket TTS model](https://huggingface.co/kyutai/pocket-tts)

The provider applies the export's character replacements and semicolon rule to
each spoken phrase before tokenization. The French export removes parentheses
around an aside while keeping its words. Exports can supply their own table.

In a voice channel, automatic mode uses RoomKit's sentence adapter. The
provider applies the export's text rules to each approved sentence and
reuses the selected voice. Set `TtsMode::Batch` for a complete reply.

## Use in Rust

```rust
use roomkit::voice::TtsProvider;
use roomkit_providers_pocket_tts::{PocketTtsConfig, PocketTtsProvider};

let config = PocketTtsConfig::from_directory(model_directory, "estelle")?;
let tts = PocketTtsProvider::new(config);
tts.warmup().await?;
let clip = tts.synthesize("Bonjour, Québec !", Some("fabien")).await?;
```

Use `synthesize` for a WAV data URL, `synthesize_stream` for PCM, or `synthesize_stream_input` to start speaking while the LLM generates more text. One generation uses the model at a time. Dropping an audio stream releases the reader immediately. Native inference stops at the next callback.

## Try it with a headset

From the repository root, install the verified export once (Python 3.12 or later):

```sh
python3 scripts/install_local_tts.py pocket
TTS_PROVIDER=pocket TTS_VOICE=estelle cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features webrtc-aec,sherpa-onnx --example voice_channel -- --sample-local-tts estelle.wav
```

Use `--profile` in place of the sample option to talk. For an offline conversation, select `STT_PROVIDER=sherpa-onnx` with installed recognition weights, and point `LLM_MODEL` at a local GGUF. `TTS_MODEL_DIR` selects another trusted, compatible Pocket export. Exercise a new export with `--sample-local-tts` before loading it in a service. Incompatible ONNX graphs can terminate the native runtime. [Recognition model setup](../roomkit-providers-sherpa-onnx/README.md#french-speech-recognition)

## Use in Python

Install `roomkit-providers[pocket-tts]>=0.13.0` and extract a trusted
export. Pass the directory containing `pocket.json`. The runtime reads
the named voices from the export. Select language and quantization at
download time.

```python
from roomkit_providers.tts.pocket import PocketTTSConfig, PocketTTSProvider

tts = PocketTTSProvider(PocketTTSConfig.from_directory(model_directory, "estelle"))
```

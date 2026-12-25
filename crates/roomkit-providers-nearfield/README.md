# RoomKit Nearfield

Keep the voice nearest to the microphone and remove noise and the people talking behind it. [Nearfield](https://github.com/Ground-State-Foundry/nearfield) runs in-process on one CPU thread, on mono 16 kHz PCM16. It needs no voice sample. Code and weights are under Apache-2.0.

## Model

Install one of the two exports with RoomKit's model catalog. Each file is 2.5 MB:

```sh
cargo run --release --locked -p roomkit-providers-local-models -- download nearfield-fast-v2.3.1
cargo run --release --locked -p roomkit-providers-local-models -- download nearfield-best-v2.3
```

| Constructor | Model | Delay | Choose it to |
|---|---|---|---|
| `NearfieldDenoiserProvider::fast` | `nearfield-fast-v2.3.1` | 48 ms | remove the most background |
| `NearfieldDenoiserProvider::best` | `nearfield-best-v2.3` | 80 ms | keep more of the caller's voice |

The provider verifies the SHA-256 of the file it opens. It links the same CPU ONNX Runtime as the RoomKit Sherpa providers.

## Voice channel

```rust
use roomkit::voice::pipeline::{AudioPipelineConfig, AudioPipelineContract};
use roomkit_providers_nearfield::NearfieldDenoiserProvider;
use std::sync::Arc;

let pipeline = AudioPipelineConfig {
    denoiser: Some(Arc::new(NearfieldDenoiserProvider::fast(model_path)?)),
    // Converts the microphone to 16 kHz mono, and the replies to the format of the transport.
    contract: Some(AudioPipelineContract::default()),
    ..Default::default()
};
```

Keep the contract when the transport may deliver another rate. On macOS a local microphone keeps the rate other applications use, often 48 or 96 kHz. The default also sends replies at 16 kHz: set `transport_outbound_format` to the rate your transport plays.

Each microphone has its own recurrent state. Every call returns one frame of the original length, at the constant delay of the table (`delay_ms()`). Frames in another format pass through unchanged, with one warning.

The microphone example uses the catalog cache by default. Set `NEARFIELD_QUALITY=best` for the other export.

```sh
DENOISE=nearfield VOICE_VAD=energy cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked \
  --example voice_channel --features webrtc-aec,nearfield -- --profile
```

## What to expect

- The model follows the nearest voice heard so far. A television, a colleague or the agent's own echo passes until the caller's first word, so keep echo cancellation on.
- Two people equally close to the microphone both pass. To keep one known speaker, use [VoxLock](../roomkit-providers-sherpa-onnx/README.md#voxlock-speaker-isolation).
- A caller alone on a poor phone line can lose a few words. Compare both sides of the filter with `DEBUG_TAPS_DIR` before you enable it for telephony.
- A very loud noise of several seconds can mute the caller for about two seconds after it.

The upstream package also levels the volume and gates the pauses after the model. This provider returns the model's output as it is. Set RoomKit's gain control in the pipeline instead.

## Test with the published models

```sh
NEARFIELD_MODELS=/path/to/both/exports DENOISE_TEST_PCM=/path/to/speech.pcm \
  cargo test --release -p roomkit-providers-nearfield -- --ignored
```

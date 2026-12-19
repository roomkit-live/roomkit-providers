# RoomKit Nemotron diarization provider

For Nemotron **Decision** classification, see [local MLX on Apple silicon](../roomkit-providers-mlx/README.md)
or [the NVIDIA API and System One servers](../roomkit-providers-system-one/README.md).

Identify up to eight speakers on a live mono 16 kHz PCM16 stream. The provider runs NVIDIA Nemotron 3 Diarization inside the application using parakeet-rs and CPU ONNX Runtime. Each stream assigns A, B and subsequent labels in order of first appearance. No enrollment or service key is required.

Download the [Sortformer v3 ONNX export](https://huggingface.co/altunenes/parakeet-rs/tree/main/nemotron-3-diarization) of the [NVIDIA model](https://huggingface.co/nvidia/Nemotron-3-Diarization). Provide the path when constructing the stage.

```rust
use std::sync::Arc;
use roomkit::VoiceChannelOptions;
use roomkit::voice::pipeline::AudioPipelineConfig;
use roomkit_providers_nemotron::NemotronDiarizationProvider;

let options = VoiceChannelOptions {
    pipeline: Some(AudioPipelineConfig {
        diarization: Some(Arc::new(NemotronDiarizationProvider::new(model_path)?)),
        ..Default::default()
    }),
    pipeline_speakers: true,
    ..Default::default()
};
```

The model buffers 640 ms of audio. The stage reports the speaker with the longest activity in the window. Confidence is the mean model probability over that speaker’s active frames. The channel can attribute a plain STT transcript to one dominant speaker, including when voices overlap. STT providers with their own diarization retain their native attribution.

## Microphone example

With the French Kroko STT and TEN-VAD models installed, run:

```sh
VOICE_DIARIZATION=nemotron STT_LANGUAGE=fr NEMOTRON_DIAR_MODEL=/path/to/nemotron3_diar_v3.onnx \
  cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features local-audio,sherpa-onnx,nemotron \
  --example voice_channel -- --diarization
```

The example also accepts a mono PCM16 WAV at 16 kHz. Without a model override it looks for `nemotron-3-diarization/nemotron3_diar_v3.onnx` in the RoomKit model cache. The example's default diarization mode uses Meta.

The local transcript displays a `Mixed voices A + B` marker when both voices reach 0.5 on the same 10 ms frame. It reports the start, end and duration on the input audio clock, including when speech continues across analysis windows. A change in the group of active voices starts a new interval. The markers identify when voices overlap. They do not assign the words in a mixed Kroko transcript to individual speakers.

Use `--diarization --profile` on the microphone or append a WAV path to replay the same audio. In each window, the profiler considers 10 ms frames where at least one speaker scores 0.5 or higher. The `Nemotron activity` line shows the two highest probabilities from the frame where the second speaker scored highest. Timestamps use the provider's input audio clock. `overlap_ms` counts the time within that window with at least two simultaneous scores at or above 0.5. The final Kroko transcript still carries a single speaker label.

## Parakeet per-speaker transcription

ParakeetMultitalkerStt uses the community Multitalker TDT model and Nemotron to decode overlapping speech on local CPU. With a local VAD the channel submits one complete passage at a time. Each binding keeps its own Sortformer speaker history while sharing the decoder. Input is 16 kHz mono PCM16. Install the export compatible with `parakeet-rs` 0.4.4 in the same model cache (the subsequent export adds a required encoder input):

```sh
hf download altunenes/parakeet-rs --revision 7f997807e4dcfae115c260a4a537a1d3bfb2e738 \
  --include 'multitalker-tdt-0.6b-v3/*' 'nemotron-3-diarization/nemotron3_diar_v3.onnx' \
  --local-dir "${ROOMKIT_MODELS_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/roomkit/models}"
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features local-audio,nemotron \
  --example voice_channel -- --diarization --multitalker INPUT.wav
```

Each line gives the speaker, the time range in seconds and the decoded words. Speaker labels are local to that run.

To use the same model in a live voice channel, run:

```sh
VOICE_DIARIZATION=parakeet cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features local-audio,sherpa-onnx,nemotron --example voice_channel -- --diarization
```

Append a WAV path to replay it through the same VAD and room routing as the microphone.
The channel publishes one message per speaker utterance after the VAD ends the passage.

To compare both modes on your own microphone, set `DEBUG_TAPS_DIR` to a recording directory when running local live diarization. After Ctrl+C, pass the take's `headset_01_raw.wav` to `--diarization --multitalker`.

### Python

Build the optional native STT binding with `maturin develop --features parakeet`.
Use a RoomKit Python checkout with binding-scoped diarization support. The
recognizer accepts the same two model paths as the Rust provider.

```python
from roomkit import VoiceChannel
from roomkit.voice.pipeline import AudioPipelineConfig
from roomkit.voice.pipeline.vad.energy import EnergyVADProvider
from roomkit_providers.stt.parakeet import ParakeetMultitalkerSTTProvider

stt = ParakeetMultitalkerSTTProvider(model_dir, diarizer_path)
voice = VoiceChannel("voice", backend=backend, stt=stt,
                     pipeline=AudioPipelineConfig(vad=EnergyVADProvider()))
```

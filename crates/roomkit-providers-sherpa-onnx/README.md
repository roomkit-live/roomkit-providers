# roomkit-providers-sherpa-onnx

Local speech processing with the native sherpa-onnx Rust library. Its first provider runs the streaming DPDFNet2 denoiser on mono 16 kHz PCM16. Each microphone has its own recurrent state. The provider returns one frame of the original length per call, with approximately 50 ms of algorithmic delay for 20 ms microphone frames.

The first build obtains the native library for the target. For an offline build, set `SHERPA_ONNX_ARCHIVE_DIR` to a directory containing the official archive for that target, or set `SHERPA_ONNX_LIB_DIR` to the extracted library directory.

## Model

Install the 16 kHz `dpdfnet2` export using RoomKit's model catalog:

```sh
python -m roomkit.local_models download dpdfnet2
```

The provider accepts the catalog's `dpdfnet2.onnx` and verifies its SHA-256 when opening it. The [upstream release](https://github.com/k2-fsa/sherpa-onnx/releases/tag/speech-enhancement-models) also distributes the file. Model loading and inference run locally.

## Voice channel

```rust
use roomkit::voice::pipeline::AudioPipelineConfig;
use roomkit_providers_sherpa_onnx::SherpaOnnxDenoiserProvider;
use std::sync::Arc;

let pipeline = AudioPipelineConfig {
    denoiser: Some(Arc::new(SherpaOnnxDenoiserProvider::dpdfnet2(model_path)?)),
    ..Default::default()
};
```

Pass the pipeline to `VoiceChannelOptions`. Add a VAD to the same config for locally segmented turns. A continuous recognizer also receives the denoised audio.

The microphone example uses the catalog cache by default. Set `DENOISE_MODEL` to use the catalog file at another path.

```sh
DENOISE=dpdfnet VOICE_VAD=energy cargo run --locked -p roomkit-providers-examples \
  --example voice_channel --features webrtc-aec,sherpa-onnx -- --profile
```

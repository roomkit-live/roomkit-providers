# roomkit-providers-sherpa-onnx

Local speech processing with the native sherpa-onnx Rust library. It supports French speech recognition and runs the streaming DPDFNet2 denoiser on mono 16 kHz PCM16. Each microphone has its own recurrent state. The provider returns one frame of the original length per call, with approximately 50 ms of algorithmic delay for 20 ms microphone frames.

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

## French speech recognition

Install the RoomKit catalog's Kroko French streaming Zipformer once:

```sh
python -m roomkit.local_models download zipformer-fr-kroko-2025-08-06
STT_PROVIDER=sherpa-onnx STT_LANGUAGE=fr cargo run --locked -p roomkit-providers-examples \
  --example voice_channel --features webrtc-aec,sherpa-onnx -- --profile
```

Recognition runs on CPU with mono 16 kHz signed little-endian PCM16. The example reads the model from the catalog cache. Set `SHERPA_STT_MODEL_DIR` to the extracted directory containing `encoder.onnx`, `decoder.onnx`, `joiner.onnx` and `tokens.txt` to use another location. The provider verifies all four files and loads the weights once.

```rust
use roomkit::VoiceChannelOptions;
use roomkit_providers_sherpa_onnx::SherpaOnnxSttProvider;
use std::sync::Arc;

let options = VoiceChannelOptions {
    stt: Some(Arc::new(SherpaOnnxSttProvider::kroko_fr(model_dir)?)),
    ..Default::default()
};
```

Partials support interruption while the caller speaks. Sherpa detects utterance boundaries in continuous mode. With `VOICE_VAD=energy`, RoomKit closes each utterance locally. On input close the recognizer processes 1.5 seconds of zero samples immediately to retain the last words. Choose the synthesizer separately with `TTS_PROVIDER`.

The [model publisher](https://huggingface.co/Banafo/Kroko-ASR/blob/de5691bd6bc42533dd620fca38ee09edb96b8e29/README.md) restricts these legacy ONNX weights to noncommercial use. The weights are downloaded separately.

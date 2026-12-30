# roomkit-providers-sherpa-onnx

Local speech processing with the native sherpa-onnx Rust library. It supports streaming and offline speech recognition and runs streaming DPDFNet2 noise suppression or VoxLock speaker isolation on mono 16 kHz PCM16. Each microphone has its own recurrent state. The provider returns one frame of the original length per call, with approximately 50 ms of algorithmic delay for DPDFNet2 on 20 ms microphone frames.

The first build obtains the native library for the target. For an offline build, set `SHERPA_ONNX_ARCHIVE_DIR` to a directory containing the official archive for that target, or set `SHERPA_ONNX_LIB_DIR` to the extracted library directory.

## Model

Install the 16 kHz `dpdfnet2` export using RoomKit's model catalog:

```sh
cargo run --release --locked -p roomkit-providers-local-models -- download dpdfnet2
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
DENOISE=dpdfnet VOICE_VAD=energy cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked \
  --example voice_channel --features webrtc-aec,sherpa-onnx -- --profile
```

## VoxLock speaker isolation

`SherpaOnnxDenoiserProvider::voxlock(model_dir, voice_sample)?` fits the same
`AudioPipelineConfig::denoiser` slot. Install the streaming VoxLock 1.2.0 INT8 export once. Its enrollment model computes the speaker features once per session.

```sh
dir=~/.cache/roomkit/models/voxlock-1.2.0-int8
mkdir -p "$dir"
for model in voxlock_enroll.onnx voxlock_chunk_int8.onnx; do
  curl -fL "https://github.com/arbazsiddiqui/voxlock/releases/download/sherpa-onnx-models-v2/$model" -o "$dir/$model"
done
```

Run the microphone example once with `--enrol`. Read the displayed passage
alone for eight seconds. The command saves a reference at
`~/roomkit-audio/references/voxlock.wav`. A successful new recording replaces it.
Select `DENOISE=voxlock` to reuse that voice, or set `VOXLOCK_VOICE_SAMPLE` to
another clean mono WAV of at least three seconds. If the selected reference
is missing, the example warns and continues without speaker isolation.

Select `VOXLOCK_ENROLLMENT=auto` for a fresh reference at each session. The
example passes `None` as the provider's voice sample. Speak alone at the
start. VoxLock passes through the microphone mix until it has collected
three seconds of detected speech. Switch back to `saved` to reuse the WAV.
Set `VOXLOCK_MODEL_DIR` to use weights outside the default cache.
Use `DEBUG_TAPS_DIR` to compare the input with the isolated voice in the
same take. [Upstream model and enrollment behavior](https://k2-fsa.github.io/sherpa/onnx/c-api/html/structSherpaOnnxOfflineSpeechDenoiserVoxLockModelConfig.html).

## Local speech recognition

`SherpaOnnxSttProvider::new` still checks the four SHA-256 digests in a
streaming export before opening it. For trusted local paths, use
`SherpaOnnxSttProvider::from_options` with `SherpaOnnxSttOptions`.
Set `mode` to `Whisper`, `Moonshine` or `Qwen3Asr` for offline recognition. For
Parakeet TDT, keep `Transducer` and set `model_type` to
`"nemo_transducer"`. These recognizers load the model on warmup or
first use. Never let a remote request select model or library files.

The default `linked` feature provides the linked runtime and other speech
stages. The Python package builds only the STT interface, opens the
installed 2.0.4 C library with `with_runtime` and shares the same decoder.
See the [CPU and CUDA installation guide](../../guide/python.md#sherpa-onnx-speech-recognition).

### Qwen3-ASR

Use the [Qwen3-ASR 0.6B INT8 export](https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-qwen3-asr-0.6B-int8-2026-03-25.tar.bz2).
Its SHA-256 is `393f8a14e2f5fb96746aaab342997a40641001fbd5bf9592a080a8329178ee96`.
Keep the tokenizer directory beside the three ONNX files. Given the
unpacked directory `root` and a PCM16 `AudioChunk` called `audio`,

```rust
use roomkit::voice::{SttAudio, SttProvider};
use roomkit_providers_sherpa_onnx::{
    SherpaOnnxSttMode, SherpaOnnxSttOptions, SherpaOnnxSttProvider,
};

let stt = SherpaOnnxSttProvider::from_options(SherpaOnnxSttOptions {
    mode: SherpaOnnxSttMode::Qwen3Asr,
    encoder: format!("{root}/encoder.int8.onnx"),
    decoder: format!("{root}/decoder.int8.onnx"),
    conv_frontend: format!("{root}/conv_frontend.onnx"),
    tokenizer: format!("{root}/tokenizer"),
    language: String::new(),
    ..Default::default()
})?;
let result = stt.transcribe(SttAudio::Chunk(audio), Some("fr-CA")).await?;
stt.close().await?;
```

An empty language requests automatic detection. A hint applies to one
passage. The model can still return the original language. This mode
produces a complete transcript per passage. Select batch mode with a
local VAD to run inference once per utterance.

## French speech recognition

The microphone example accepts a built-in preset or a trusted model definition on disk. For French with multilingual Nemotron, install the 560 ms INT8 catalog export and select it at startup:

```sh
cargo run --release --locked -p roomkit-providers-local-models -- download nemotron-3.5-asr-streaming-0.6b-560ms-int8
STT_PROVIDER=sherpa-onnx SHERPA_STT_MODEL=nemotron STT_LANGUAGE=fr \
  cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features local-audio --example voice_channel \
  --features webrtc-aec,sherpa-onnx -- --profile
```

The example defaults to the Kroko French preset when `STT_PROVIDER=sherpa-onnx` is selected. Install it with `cargo run --release --locked -p roomkit-providers-local-models -- download zipformer-fr-kroko-2025-08-06`. [Banafo's terms for the legacy ONNX weights](https://huggingface.co/Banafo/Kroko-ASR/blob/de5691bd6bc42533dd620fca38ee09edb96b8e29/README.md) restrict that export to noncommercial use. [Nemotron's model card](https://huggingface.co/nvidia/nemotron-3.5-asr-streaming-0.6b) lists its supported languages and license.

## Use another streaming transducer

Set `SHERPA_STT_MODEL=/path/to/model.json` and use the same binary. The [Nemotron definition](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/voice/voice_channel/models/nemotron.json) and [Kroko definition](models/kroko-fr.json) are complete examples. Specify the encoder, decoder, joiner and tokens from a trusted, compatible sherpa-onnx export. Each entry contains its path and expected SHA-256. Relative weights resolve next to the definition. For presets, the example uses the RoomKit model cache. `SHERPA_STT_MODEL_DIR` overrides the weights directory in either case.

Check a new definition in a separate process before loading it in a service. The native runtime can terminate its host when valid ONNX files are assigned incompatible roles, even if their checksums match. This command loads the weights and decodes silence using only the local recognizer:

```sh
SHERPA_STT_MODEL=/path/to/model.json voice_channel --check-stt-model
```

Use `"language": {"fixed": "fr"}` for a monolingual export. For models accepting a native language prompt on each stream, use `"language": {"stream": "auto"}` or a supported language code. `STT_LANGUAGE` overrides that default in the example. Definitions can declare `supported_languages` to reject unsupported prompts before inference. Nemotron accepts both `fr` and `fr-CA` and preserves the selected locale. `tail_padding_ms` sets the zero samples processed at input close to preserve the last word. The two presets use 660 ms for Nemotron and 1500 ms for Kroko.

```rust
use roomkit::VoiceChannelOptions;
use roomkit_providers_sherpa_onnx::{SherpaOnnxSttConfig, SherpaOnnxSttProvider};
use std::sync::Arc;

let mut config = SherpaOnnxSttConfig::from_json(&std::fs::read_to_string(definition)?)?;
config.set_language("fr")?;
let options = VoiceChannelOptions {
    stt: Some(Arc::new(SherpaOnnxSttProvider::new(config, model_dir)?)),
    ..Default::default()
};
```

The provider loads the weights once. Each input stream has its own decoder for mono 16 kHz PCM16 on CPU. Partials support interruption during playback. Sherpa detects utterance boundaries in continuous mode. With `VOICE_VAD=energy` or `VOICE_VAD=ten`, RoomKit closes the utterances locally. Choose the synthesizer independently with `TTS_PROVIDER`.

## Wake phrases

`SherpaOnnxWakeWordDetector` waits for French phrases you choose at run time, without training a model for each one. It transcribes with the Kroko French export on CPU and compares the sound of the words with each phrase. Install the weights with `cargo run --release --locked -p roomkit-providers-local-models -- download zipformer-fr-kroko-2025-08-06`. [Their terms](https://huggingface.co/Banafo/Kroko-ASR/blob/de5691bd6bc42533dd620fca38ee09edb96b8e29/README.md) restrict that export to noncommercial use. [TinyASR](../roomkit-providers-tinyasr/README.md#compared-with-kroko) detects phrases the same way on weights that allow commercial use.

```rust
use roomkit::voice::{WakeWordListener, WakeWordListenerOptions};
use roomkit_providers_sherpa_onnx::{SherpaOnnxWakeWordConfig, SherpaOnnxWakeWordDetector};
use std::sync::Arc;

let detector = SherpaOnnxWakeWordDetector::kroko_fr(
    model_dir,
    &["salut marcel"],
    &SherpaOnnxWakeWordConfig::default(),
)?;
let listener = WakeWordListener::new(microphone, Arc::new(detector), WakeWordListenerOptions::default());
let wake = listener.listen().await?;
// Pass wake.session_metadata() to the session: it replays the phrase and the request.
```

Prefer a phrase of two words or more. One with fewer than five sounds is refused, because it occurs by chance in ordinary speech. Raise `max_distance` to accept looser pronunciations, at the cost of more false wakes. The [wake word example](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/voice/wake_word/main.rs) opens a GPT-Live call this way, and can play music on Spotify through an MCP server.

## Voice activity detection

Install the `ten-vad` export with `cargo run --release --locked -p roomkit-providers-local-models -- download ten-vad`. Set `VOICE_VAD=ten` in the voice channel example to detect speech locally with any recognizer. TEN-VAD processes mono 16 kHz PCM16 on CPU. To load another trusted export of the same TEN-VAD architecture, use `SherpaOnnxVadProvider::from_export` with its path and SHA-256. Set `TEN_VAD_THRESHOLD` in the example to tune the speech probability (default 0.35). Each stream has its own detector. RoomKit keeps up to one second of pre-roll for the first word and closes the turn after 500 ms of silence by default.

```rust
use roomkit::voice::pipeline::AudioPipelineConfig;
use roomkit_providers_sherpa_onnx::{SherpaOnnxVadConfig, SherpaOnnxVadProvider};
use std::sync::Arc;

let vad = SherpaOnnxVadProvider::new(model_path, SherpaOnnxVadConfig::default())?;
let pipeline = AudioPipelineConfig {
    vad: Some(Arc::new(vad)),
    ..Default::default()
};
```

## French speech synthesis

In automatic mode RoomKit supplies each approved sentence to the same
loaded engine. The Sherpa-ONNX callback streams PCM as it becomes available.
Use `TtsMode::Batch` to synthesize the complete reply in one call.

The French Kokoro provider loads a multilingual v1.0 INT8 ONNX model in process. It converts French text to IPA with a Rust phonemizer and returns mono PCM16 at the model's native rate (24 kHz with this export). `ff_siwis` is speaker 30. [Kokoro model](https://huggingface.co/hexgrad/Kokoro-82M) · [Sherpa-ONNX TTS releases](https://github.com/k2-fsa/sherpa-onnx/releases/tag/tts-models)

```rust
use roomkit::voice::TtsProvider;
use roomkit_providers_sherpa_onnx::{KokoroFrench, SherpaOnnxTtsProvider};

let tts = SherpaOnnxTtsProvider::new(KokoroFrench::from_directory(model_directory));
tts.warmup().await?;
let clip = tts.synthesize("Bonjour, Québec !", None).await?;
```

From the repository root, install the archive once (Python 3.12 or later):

```sh
python3 scripts/install_local_tts.py kokoro
TTS_PROVIDER=sherpa-onnx cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features webrtc-aec,sherpa-onnx --example voice_channel -- --sample-local-tts siwis.wav
```

The same binary accepts `--profile` for a microphone conversation. Set `TTS_MODEL_DIR` to a compatible trusted Kokoro export and `TTS_VOICE` to its speaker index. The phonemizer in this example reads French. `synthesize_stream_input` buffers a clause or short phrase for the native engine. Dropping the stream stops output immediately and native generation stops at its next callback. Use `--sample-local-tts` as a standalone check before using custom graphs in a service.

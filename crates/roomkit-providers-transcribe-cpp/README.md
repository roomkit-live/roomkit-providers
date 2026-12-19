# Embedded Cohere speech recognition

`TranscribeCppSttProvider` in Rust and `TranscribeCppSTTProvider` in Python
run [transcribe.cpp](https://github.com/handy-computer/transcribe.cpp/tree/v0.6.0)
in the application process. The Rust library and Python extension link the
engine statically. There is no inference server, child process or separate
Python runtime. The recognizer opens a local model and sends no audio over
the network.

## Weights

Download **one** transcribe.cpp GGUF before going offline. Start with
[Nano Q8_0](https://huggingface.co/handy-computer/cohere-transcribe-2.0-nano-gguf)
(528 MB). The [larger model](https://huggingface.co/handy-computer/cohere-transcribe-2.0-gguf)
(2.35 GB at Q8_0) trades more compute for accuracy. MLX conversions and
llama.cpp projector files use different layouts.

```sh
hf download handy-computer/cohere-transcribe-2.0-nano-gguf cohere-transcribe-2.0-nano-Q8_0.gguf --revision e964315c3683c5c767418452ccce0819f455ac11 --local-dir models
```

```sh
hf download handy-computer/cohere-transcribe-2.0-gguf cohere-transcribe-2.0-Q8_0.gguf --revision c5ee570b152bafdede71a08da15a10526d889209 --local-dir models
```

Check the downloaded file with `sha256sum` or PowerShell's `Get-FileHash`.

| File | SHA-256 |
| --- | --- |
| Nano Q8_0 | `2afb16bce03e75f2c25aefc3dbc0eaba8734a98a6ddb3bba50147d6b6fcbcd89` |
| Full Q8_0 | `5541edf296d1c2eac72aa299d653ad750dc1161c8986e1a3df560c3f1507d9ca` |

Use trusted models. The engine may memory-map the file. Close the recognizer
before replacing the weights.

## Build and select a device

A source build needs Rust, CMake and a C++ compiler. The CPU backend is built
in. Apple silicon macOS builds also enable Metal. On Linux and Windows,
enable Vulkan to use a compatible GPU. Install the Vulkan SDK for the build
(including `glslc` and SPIR-V headers), and the Vulkan loader and driver on
the target machine. On Ubuntu the build packages are `libvulkan-dev glslc
spirv-headers`. On Windows use MSVC and the [Windows Vulkan prerequisites](https://github.com/handy-computer/transcribe.cpp/blob/main/docs/build-windows.md).
The MSVC build uses the same Rust feature as Linux.

For cross-compilation with MinGW, link the C++ and threading runtimes
statically together. Mixing a shared `libstdc++-6.dll` with Rust's static
winpthreads can crash during model loading. The x86-64 GNU build was
tested under Wine with CPU and Vulkan. Native Windows uses MSVC by default.

| Build | CPU / Apple silicon | With Vulkan |
| --- | --- | --- |
| Rust provider | `cargo build --locked -p roomkit-providers-transcribe-cpp` | add `--features vulkan` |
| Python extension from this checkout | `maturin develop --locked --release` | add `--features transcribe-vulkan` |
| Rust voice example | `--features local-audio,transcribe-cpp` | `--features local-audio,transcribe-vulkan` |

Run maturin in an activated Python 3.12+ virtual environment. For a wheel,
use `maturin build --locked --release --features transcribe-vulkan` and
install the resulting wheel on a machine with the Vulkan loader.

The default `backend="auto"` tries available GPUs and falls back to CPU
when none initializes. Explicit `cpu`, `vulkan` or `metal` requires that
backend. A custom transcribe.cpp build with CUDA enabled also accepts
`cuda`. The default builds do not require the CUDA toolkit.
Vulkan builds need the system loader even when selecting CPU. Use the
default build on machines without the loader.

## Python

```python
import asyncio
import wave

from roomkit.voice import AudioChunk
from roomkit_providers.stt.transcribe_cpp import TranscribeCppSTTProvider


async def main():
    stt = TranscribeCppSTTProvider(
        "models/cohere-transcribe-2.0-nano-Q8_0.gguf",
        backend="auto",
        language="en",
    )
    try:
        await stt.warmup()
        with wave.open("sample.wav") as wav:
            if (wav.getframerate(), wav.getnchannels(), wav.getsampwidth()) != (16000, 1, 2):
                raise ValueError("expected mono 16 kHz PCM16")
            audio = AudioChunk(data=wav.readframes(wav.getnframes()))
        print((await stt.transcribe(audio)).text)
    finally:
        await stt.close()


asyncio.run(main())
```

## Rust

```rust,no_run
use roomkit::voice::{SttAudio, SttProvider};
use roomkit_providers_transcribe_cpp::{TranscribeCppSttOptions, TranscribeCppSttProvider};

async fn recognize(audio: SttAudio) -> Result<String, roomkit::ChannelError> {
    let stt = TranscribeCppSttProvider::new(
        "models/cohere-transcribe-2.0-nano-Q8_0.gguf".into(),
        &TranscribeCppSttOptions::default(),
    )?;
    stt.warmup().await?;
    let result = stt.transcribe(audio, Some("en")).await;
    stt.close().await?;
    Ok(result?.text)
}
```

Use a Tokio runtime. Keep the provider across utterances. Warmup loads the
model and decodes silence to prepare the device. Otherwise the first nonempty
call loads the model. One session runs at a time on the blocking pool.
Cancelling an in-flight call requests a native abort. The next call waits for
the session to be available. Closing waits for the session, releases the model
and prevents further use.

## Input and previews

Pass a mono 16 kHz PCM16 chunk or frame. Empty audio and digital silence
yield empty text. Nonempty audio must contain at least 20 ms. The engine
splits long recordings internally. Use voice activity detection to separate
utterances with long pauses. The decoder can miss speech after a long
silence or produce words during the pause.

`language` defaults to `auto`. RoomKit's `multi` also requests
detection. Regional tags use the base language. A per-call hint applies only
to that call. Cohere does not report the detected language.
`transcript_mode` defaults to `clean`. Select `verbatim` to keep disfluencies.

Both models decode complete passages. In RoomKit versions with the streaming
STT adapter, give the provider to a voice channel with a local VAD for
automatic previews. The adapter replays growing prefixes and decodes the
complete utterance at the end. Its default limit is 30 seconds. Select
batch mode for one decode per utterance.

Check the model in the Rust example without opening a microphone. Set
`STT_BACKEND=vulkan` to require the GPU, or omit it for automatic selection.

```sh
export STT_PROVIDER=transcribe-cpp STT_MODEL=models/cohere-transcribe-2.0-nano-Q8_0.gguf
export STT_BACKEND=vulkan STT_LANGUAGE=en STT_TRANSCRIPT_MODE=clean
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features local-audio,transcribe-vulkan --example voice_channel -- --check-stt-model
```

Use the same settings for the [headset example](../../README.md#talk-to-a-local-lfm3-model-with-deepgram-and-elevenlabs).
Local energy VAD is selected automatically.

On Windows, run the same example from a Developer PowerShell with the
Vulkan SDK installed.

```powershell
$env:STT_PROVIDER = "transcribe-cpp"
$env:STT_MODEL = "models\cohere-transcribe-2.0-nano-Q8_0.gguf"
$env:STT_BACKEND = "vulkan"
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features local-audio,transcribe-vulkan --example voice_channel -- --check-stt-model
```

To check real speech and previews without a microphone, set `STT_MODEL`
and point `STT_WAV` at a 2–30 second speech clip in the format above.

```sh
cargo test --locked -p roomkit-providers-transcribe-cpp --features vulkan local_speech -- --ignored
```

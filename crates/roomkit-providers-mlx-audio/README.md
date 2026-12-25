# Local speech recognition with MLX Audio

`MLXAudioSTTProvider` in Python and `MlxAudioSttProvider` in Rust share one
recognizer. It accepts local MLX conversions of Cohere Transcribe 2 and
Transcribe 2 Nano on Apple silicon. Both checkpoints use the
`cohere_asr_v2` model type.

## Setup

Create a dedicated interpreter with MLX Audio. Keep the original path to
the virtual environment's Python executable, including when it is a symlink.

```sh
uv venv --python 3.12 .venv-mlx
uv pip install --python .venv-mlx/bin/python 'mlx-audio==0.6.12'
hf download mlx-community/cohere-transcribe-2.0-nano-6bit \
  --revision bcfe9cf6e6e81ee292267957db51aca8709ed5f6 --local-dir models/nano
```

For the larger model, download
[`mlx-community/cohere-transcribe-2.0-6bit`](https://huggingface.co/mlx-community/cohere-transcribe-2.0-6bit)
at revision `5084d9c8cb806833dbd92568fb333dfb12a4c49a`.
See the [Nano model card](https://huggingface.co/mlx-community/cohere-transcribe-2.0-nano-6bit)
for the smaller checkpoint. The provider reads files already on disk and
starts its worker in offline mode. The worker drops `OPENAI_API_KEY` and
`TYPESAFE_API_KEY` before starting Python. Other environment variables
may still be inherited. Choose a trusted interpreter and model
directory. Audio stays on the machine.

## Word timestamps

Set `word_timestamps=True` in Python. In Rust, use
`MlxAudioSttProvider::new_with_word_timestamps(model, python, options, true)`.
The original constructor and `MlxAudioSttOptions` literals remain compatible.
Alignment defaults to off.
The result's `words` array contains the recognized `word` and its `start`
and `end` in seconds from the beginning of the submitted passage. Preview
times may change. Empty audio or a passage without aligned words gives an
empty array. Alignment adds computation and needs the alignment weights
and tokenizer in the local model directory.

## Python

Pass mono PCM16 at 16 kHz in an `AudioChunk` or `AudioFrame`, up to 30 seconds
per call. A per-call language overrides the default for that call alone.
`auto` and RoomKit's `multi` request detection. Regional tags such as `fr-CA`
select the base language. The model echoes its prompt language, so the
recognizer leaves the reported language unset.

```python
from pathlib import Path
from roomkit_providers.stt.mlx_audio import MLXAudioSTTProvider

recognizer = MLXAudioSTTProvider(
    Path("models/nano"),
    Path.cwd() / ".venv-mlx/bin/python",
    language="fr",
    transcript_mode="clean",
)

async def recognize(audio):
    await recognizer.warmup()
    try:
        return await recognizer.transcribe(audio)
    finally:
        await recognizer.close()
```

On RoomKit versions with `stt_mode`, pass the recognizer directly to
`VoiceChannel` with a local voice activity detector (VAD). The default
`auto` mode sees `supports_batch_previews` and installs RoomKit's
`StreamingSTTAdapter`. Each update replaces the preceding preview.
The final pass reads the whole utterance. Set `stt_mode="batch"` to
spend only one inference per utterance.

```python
from roomkit import VoiceChannel
from roomkit.voice.pipeline import AudioPipelineConfig

def channel(backend, vad):
    return VoiceChannel(
        "voice", backend=backend, stt=recognizer,
        pipeline=AudioPipelineConfig(vad=vad),
    )
```

To get previews from a separate native recognizer, pass
`StreamingSTTAdapter(recognizer, preview=other_recognizer)` as `stt`.
The adapter warms up and closes both engines.

With a RoomKit version that includes the adapter, replay a mono 16 kHz WAV
at its original speed to see the provisional and final text.

```sh
python ../roomkit-examples/python/voice/providers/mlx_audio_stt.py sample.wav --model-dir models/nano \
  --python-executable "$PWD/.venv-mlx/bin/python" --language fr
```

## Rust

```rust
use roomkit_providers_mlx_audio::{MlxAudioSttOptions, MlxAudioSttProvider};
use std::path::PathBuf;

let recognizer = MlxAudioSttProvider::new(
    PathBuf::from("models/nano"),
    std::env::current_dir()?.join(".venv-mlx/bin/python"),
    MlxAudioSttOptions { language: "fr".into(), ..Default::default() },
)?;
```

The recognizer implements `roomkit::voice::SttProvider`. With a local VAD,
`VoiceChannelOptions` selects the same adapter under `SttMode::Auto`.
Use `SttMode::Batch` to disable the extra passes.

Use a Tokio
runtime with I/O and timers enabled. The first nonempty call or `warmup`
starts the private worker. One worker handles one request at a time. A
cancelled preview already in flight drains its reply before the next call.
A failed or timed-out worker is discarded. The next call starts a new one.

The defaults are `auto` for language, `clean` for transcript mode, 256 output
tokens and 60 seconds per model load or inference. Set `transcript_mode` to
`verbatim` to keep disfluencies. Adjust `max_tokens` for longer passages.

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
starts its worker in offline mode. Choose a trusted interpreter and model
directory. Audio stays on the machine.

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

For live text, wrap the recognizer in RoomKit's `StreamingSTTAdapter` and
configure local VAD on the voice channel. Each update replaces the preceding
preview. At the end of the utterance the model reads all the audio again.
A separate native streaming provider may supply the previews through the
adapter's `preview` parameter. The adapter warms up and closes both engines.

```python
from roomkit.voice.stt import StreamingSTTAdapter

stt = StreamingSTTAdapter(recognizer)
```

With a RoomKit version that includes the adapter, replay a mono 16 kHz WAV
at its original speed to see the provisional and final text.

```sh
python examples/mlx_audio_stt.py sample.wav --model-dir models/nano \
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

The recognizer implements `roomkit::voice::SttProvider`. Use a Tokio
runtime with I/O and timers enabled. The first nonempty call or `warmup`
starts the private worker. One worker handles one request at a time. A
cancelled preview already in flight drains its reply before the next call.
A failed or timed-out worker is discarded. The next call starts a new one.

The defaults are `auto` for language, `clean` for transcript mode, 256 output
tokens and 60 seconds per model load or inference. Set `transcript_mode` to
`verbatim` to keep disfluencies. Adjust `max_tokens` for longer passages.

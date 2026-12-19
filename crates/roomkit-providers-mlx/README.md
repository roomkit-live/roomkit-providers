# Nemotron Decision on Apple silicon with MLX

Run [NVIDIA Nemotron 3.5 Decision 8B BF16](https://huggingface.co/nvidia/NVIDIA-Nemotron-3.5-Decision-8B-BF16)
on a Mac with Metal. Rust and Python use the same local worker. The worker
loads the original safetensors directly, runs offline and keeps the weights
in memory between calls. No API key, HTTP server or model conversion is
required. For NVIDIA's hosted endpoint see [System One](../roomkit-providers-system-one/README.md).

## Setup

Run these commands from the repository root in a native arm64 shell.
Allow about 17 GB of disk space for the weights, plus room for the Python
environment. Unified memory must also accommodate the weights, activations
and other running applications. Start with short inputs.

```sh
uv venv --python 3.12 .venv-mlx-decisions
export CLASSIFIER_PYTHON="$PWD/.venv-mlx-decisions/bin/python"
uv pip install --python "$CLASSIFIER_PYTHON" \
  'mlx==0.32.4' 'mlx-lm==0.32.2' 'transformers==5.27.1' 'huggingface-hub==2.7.0'
"$CLASSIFIER_PYTHON" -c 'import mlx.core as mx; assert mx.metal.is_available(), "Metal unavailable"'
```

Download the pinned checkpoint once. Rerunning this command reuses the
Hugging Face cache. Review the license on the model card. Use a trusted
interpreter and checkpoint. The worker disables remote model code.

```sh
export CLASSIFIER=mlx
export CLASSIFIER_MODEL="$(
  .venv-mlx-decisions/bin/hf download nvidia/NVIDIA-Nemotron-3.5-Decision-8B-BF16 \
    --revision 23d5cfcfa6df559b92b1d4be81c7d980055f829e \
    --include '*.json' --include '*.jinja' --include '*.safetensors' \
    --include LICENSE --include NOTICE --quiet
)"
```

Keep the path to the virtual environment's Python executable even when it
is a symlink. In a fresh shell set all three variables again. You can also
point `CLASSIFIER_MODEL` directly at the downloaded snapshot directory.

## Check all three decisions

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example decisions -- --live
```

With `CLASSIFIER=mlx`, `--live` runs the local model. Without the flag the
example uses scripted answers. The first message should yield `cancel`,
a cancellation probability above 0.5 and urgency above 1. The second
should yield `move` with both values below those thresholds. The command
exits with an error if a check fails. The same variables select the
classifier in `voice_channel` and `voice_local_agent`. Speech recognition
and the reply model have their own settings.

## Python

In your application environment, [build and install the wheel from this
checkout](../../guide/python.md#installation). The dedicated MLX environment
above only runs the worker.

```python
import asyncio
import os

from roomkit.classifiers import ChoiceQuestion, ScoreQuestion, YesNoQuestion
from roomkit_providers.classifiers.mlx import MLXClassifier


async def main():
    async with MLXClassifier(
        os.environ["CLASSIFIER_MODEL"], os.environ["CLASSIFIER_PYTHON"]
    ) as classifier:
        await classifier.start()
        answers = await classifier.classify(
            {"message": "Please move my appointment to next month. No rush."},
            {
                "cancel": YesNoQuestion("Cancel without rebooking?"),
                "action": ChoiceQuestion("Which action?", {
                    "cancel": "Cancel entirely", "move": "Change the date"
                }),
                "urgency": ScoreQuestion("How urgent?", ("No rush", "Normal", "Immediate")),
            },
        )
        print(answers.yes("cancel"), answers.choice("action"), answers.score("urgency"))


asyncio.run(main())
```

To check both an urgent cancellation and a non-urgent change of date with
the installed Python package, run the local integration test from the
repository root with the same three exported variables.

```sh
python -I -m unittest discover -s tests/python -p test_classifiers.py -k test_mlx_decisions -v
```

## Rust

```rust
use roomkit_ai::classifiers::{Classifier, Question, Questions, SharedState, YesNoQuestion};
use roomkit_providers_mlx::MlxClassifier;
use std::path::PathBuf;

async fn cancel(model: PathBuf, python: PathBuf) -> Result<f64, roomkit::ChannelError> {
    let classifier = MlxClassifier::new(model, python, Default::default())?;
    classifier.start().await?;
    let questions = Questions::new();
    questions.insert("cancel", Question::YesNo(YesNoQuestion::new("Cancel without rebooking?")));
    let state = SharedState::new(serde_json::json!("Please cancel my appointment."));
    let answers = classifier.classify(&state, &questions).await?;
    classifier.close().await?;
    answers.yes("cancel")
}
```

## Runtime behavior

- Call `start()` to warm up before a conversation or let the first call
  load the model. Reuse one classifier and close it when finished.
- Each batch shares text or JSON state. The worker evaluates each question
  separately with bidirectional attention and scores the model's candidate
  labels at the decision token. Input beyond the context limit is rejected.
- Batches run one at a time. The default 60-second timeout includes queueing
  and startup. Set `timeout=` in Python or `MlxClassifierOptions.timeout` in
  Rust for longer requests. A cancelled or timed-out inference discards the
  worker. The next call reloads the model.
- If loading fails, check the Python path, Metal availability, all four
  weight shards, `decision.json`, the tokenizer and `decision_template.jinja`.
  An ordinary chat checkpoint lacks the trained decision tokens.

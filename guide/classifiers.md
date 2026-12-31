# Decision classifiers

A classifier answers a batch of named questions about the same state. Use
`answers.yes(name)` for a probability, `answers.choice(name)` for the selected
option or `answers.score(name)` for the expected level (starting at zero).
The choice and score answers also carry their probabilities.

The [Python package](python.md#installation) includes these classifiers.

| `CLASSIFIER` in the examples | Rust type | Python module under `roomkit_providers.classifiers` | Default model and settings |
| --- | --- | --- | --- |
| `jev` | `JevClassifier` | `jev.JevClassifier` | `jev-latest` or `TYPESAFE_DEFAULT_MODEL`, with `TYPESAFE_API_KEY` |
| `gemini` | `GeminiClassifier` | `gemini.GeminiClassifier` | [`gemini-decision-2`](https://aistudio.google.com/docs/decisions-api), with `GEMINI_API_KEY` |
| `openai` | `OpenAiClassifier` | `openai.OpenAIClassifier` | [`gpt-6-luna`](https://developers.openai.com/api/docs/guides/decisions), with `OPENAI_API_KEY` |
| `llamacpp` | `LlamaCppClassifier` | `llamacpp.LlamaCppClassifier` | Managed `LiquidAI/d1-2B-GGUF:Q8_0` or a running server with `CLASSIFIER_BASE_URL` **including** `/v1` and `CLASSIFIER_MODEL` |
| `mlx` | `MlxClassifier` | `mlx.MLXClassifier` | [Nemotron 3.5 Decision on Apple silicon](../crates/roomkit-providers-mlx/README.md) with a local snapshot in `CLASSIFIER_MODEL` and an absolute interpreter path in `CLASSIFIER_PYTHON` |
| `system_one` | `SystemOneClassifier` | `system_one.SystemOneClassifier` | Set the server root in `CLASSIFIER_BASE_URL` **without** `/v1` and the served model in `CLASSIFIER_MODEL` |
| `nemotron` | `SystemOneClassifier` | `system_one.SystemOneClassifier` | [NVIDIA Nemotron 3.5 Decision 8B BF16](https://huggingface.co/nvidia/NVIDIA-Nemotron-3.5-Decision-8B-BF16) on a compatible System One server |

Both `voice_channel` and `voice_local_agent` read these variables. The default
is `off` for a fixed reply model and `jev` when routing between models.
`CLASSIFIER_MODEL` overrides any default. The selected classifier receives
the conversation even when the reply model runs locally.

To run Nemotron locally on Apple silicon, follow the [MLX setup](../crates/roomkit-providers-mlx/README.md#setup).
The worker keeps the weights loaded between batches and runs offline.

For an existing Nemotron server on port 8000, set the following before
running either example. The client posts to `/v1/systemone`. Use
`CLASSIFIER_MODEL` if the server uses an alias. Both `system_one` and
`nemotron` accept an optional `CLASSIFIER_API_KEY` and allow plain HTTP
only on loopback. The server hosts the weights.

```sh
export CLASSIFIER=nemotron
export CLASSIFIER_BASE_URL=http://127.0.0.1:8000
```

In Python, use RoomKit's own questions and answers. The native providers
require no vendor SDK. Supply the API key explicitly for Gemini and OpenAI.
Passing a Python SDK client explicitly with `client=`
uses the adapter in this package and leaves the client open.

```python
import os
from roomkit import ChoiceQuestion, YesNoQuestion
from roomkit_providers.classifiers.gemini import GeminiClassifier

async def decide(text: str):
    async with GeminiClassifier(os.environ["GEMINI_API_KEY"]) as classifier:
        answers = await classifier.classify(text, {
            "done": YesNoQuestion("Has the caller finished speaking?"),
            "route": ChoiceQuestion("Which team?", {"sales": "Orders", "help": "Support"}),
        })
        return answers.yes("done"), answers.choice("route")
```

For Rust, import the classifier from its provider crate and the trait from
`roomkit_ai`. Pass the API key directly to the Gemini or OpenAI constructor.

```rust
use roomkit_ai::classifiers::{Classifier, Question, Questions, SharedState, YesNoQuestion};
use roomkit_providers_openai::OpenAiClassifier;

async fn finished(key: &str, text: &str) -> Result<f64, roomkit::ChannelError> {
    let classifier = OpenAiClassifier::new(Some(key), Default::default())?;
    let questions = Questions::new();
    questions.insert("done", Question::YesNo(YesNoQuestion::new("Is the turn complete?")));
    let state = SharedState::new(serde_json::json!(text));
    let answers = classifier.classify(&state, &questions).await?;
    classifier.close().await?;
    answers.yes("done")
}
```

For Gemini and OpenAI, `classify` sends structured state as JSON text.
Use `classify_content` on a native client for Gemini content blocks or
OpenAI input messages with media. For a model that supports JSON schemas,
`roomkit_providers_client::decisions::LlmClassifier` gives discrete answers.
For scripted tests, use `roomkit_ai::classifiers::MockClassifier`. Python
exposes RoomKit's `LLMClassifier` and `MockClassifier` directly from
`roomkit_providers.classifiers`.

## Test a classifier

Run the [decision example](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/models/decisions.rs) from the repository
root. By default it uses a scripted System One server on loopback, even
when API keys are set. It needs no microphone, reply model or GPU.

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example decisions
```

To test a model, configure the selected provider as listed above and
add `--live`. This sends two sample messages, each with three questions.
Hosted requests may incur charges.

```sh
# After the MLX setup above, both sample messages stay on the Mac.
CLASSIFIER=mlx cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example decisions -- --live

CLASSIFIER=gemini cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example decisions -- --live
CLASSIFIER=nemotron CLASSIFIER_BASE_URL=http://127.0.0.1:8000 \
  cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example decisions -- --live
```

To try Nemotron without a GPU, get a preview-enabled key from
[NVIDIA Build](https://build.nvidia.com/nvidia/nemotron-3.5-decision-8b)
and set `NVIDIA_API_KEY` in your shell. The [hosted API](https://build.nvidia.com/nvidia/nemotron-3.5-decision-8b/apireference)
expects text in `state` and uses its own model ID. The example sends only
the two fixed sample messages and their questions.

```sh
CLASSIFIER=nemotron \
CLASSIFIER_BASE_URL=https://integrate.api.nvidia.com \
CLASSIFIER_MODEL=nvidia/nemotron-3.5-decision-8b \
CLASSIFIER_API_KEY="${NVIDIA_API_KEY:?Set NVIDIA_API_KEY first}" \
  cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example decisions -- --live
```

The first message asks for an urgent cancellation. Expect `cancel`, a
cancellation probability above 0.5 and an urgency score above 1 out of 2.
The second asks to reschedule without urgency. Expect `move` and values
below both thresholds. The example prints each batch and elapsed time.
A failed check or request returns a nonzero exit code. These two cases
check basic behavior. Use representative conversations to assess accuracy.

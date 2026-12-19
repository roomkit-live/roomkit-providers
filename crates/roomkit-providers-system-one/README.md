# System One decisions

`SystemOneClassifier` sends a batch of RoomKit questions and their shared
state to `POST /v1/systemone`. The server runs the model. To run the same
NVIDIA checkpoint on an Apple silicon Mac without a server, follow the
[local MLX guide](../roomkit-providers-mlx/README.md).

## Test a server

Run the [decisions example](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/models/decisions.rs) from the
repository root. Without `--live` it uses a scripted loopback server.
With `--live` it sends two appointment requests and checks the probability
of cancellation, the requested action and urgency on a 0–2 scale.

For the [NVIDIA hosted API](https://build.nvidia.com/nvidia/nemotron-3.5-decision-8b/apireference),
set `NVIDIA_API_KEY` in your shell. The hosted endpoint accepts text state
and uses the following model ID. Calls may incur charges.

```sh
CLASSIFIER=nemotron \
CLASSIFIER_BASE_URL=https://integrate.api.nvidia.com \
CLASSIFIER_MODEL=nvidia/nemotron-3.5-decision-8b \
CLASSIFIER_API_KEY="${NVIDIA_API_KEY:?Set NVIDIA_API_KEY first}" \
  cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example decisions -- --live
```

For a server already running on your machine, supply its root URL without
`/v1`. Use the alias configured on the server for `CLASSIFIER_MODEL`.

```sh
CLASSIFIER=system_one CLASSIFIER_BASE_URL=http://127.0.0.1:8000 \
CLASSIFIER_MODEL=nvidia/NVIDIA-Nemotron-3.5-Decision-8B-BF16 \
  cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example decisions -- --live
```

The `nemotron` selector defaults to the full
[checkpoint ID](https://huggingface.co/nvidia/NVIDIA-Nemotron-3.5-Decision-8B-BF16)
shown in the second command. Both selectors accept an optional bearer token
in `CLASSIFIER_API_KEY`. Use HTTPS outside loopback. The same variables work
in `voice_channel` and `voice_local_agent`, which send conversation state to
the selected server. The generic classifier supports JSON state when the
server accepts it.

## Python

[Build the Python wheel from this checkout](../../guide/python.md#installation).
Pass credentials directly to the provider. The `CLASSIFIER_*` variables
above configure the Rust examples.

```python
import asyncio
import os

from roomkit.classifiers import ChoiceQuestion, ScoreQuestion, YesNoQuestion
from roomkit_providers.classifiers.system_one import SystemOneClassifier


async def main():
    async with SystemOneClassifier(
        "https://integrate.api.nvidia.com",
        model="nvidia/nemotron-3.5-decision-8b",
        api_key=os.environ["NVIDIA_API_KEY"],
    ) as classifier:
        answers = await classifier.classify("Cancel my appointment immediately.", {
            "cancel": YesNoQuestion("Does the caller want to cancel?"),
            "action": ChoiceQuestion("What should we do?", {
                "cancel": "Cancel entirely", "move": "Change the appointment date"
            }),
            "urgency": ScoreQuestion("How urgent?", ("No rush", "Normal", "Immediate")),
        })
        print(answers.yes("cancel"), answers.choice("action"), answers.score("urgency"))


asyncio.run(main())
```

## Rust

The constructor takes the server root, served model ID and options. The
default timeout is 10 seconds, including retries. For an authenticated
server set `SystemOneClassifierOptions.api_key` to `Some(token)`.

```rust
use roomkit_ai::classifiers::{Classifier, Question, Questions, SharedState, YesNoQuestion};
use roomkit_providers_system_one::SystemOneClassifier;

async fn cancel(text: &str) -> Result<f64, roomkit::ChannelError> {
    let classifier = SystemOneClassifier::new(
        "http://127.0.0.1:8000",
        "nvidia/NVIDIA-Nemotron-3.5-Decision-8B-BF16",
        Default::default(),
    )?;
    let state = SharedState::new(serde_json::json!(text));
    let questions = Questions::new();
    questions.insert("cancel", Question::YesNo(YesNoQuestion::new("Cancel the appointment?")));
    let answers = classifier.classify(&state, &questions).await?;
    classifier.close().await?;
    answers.yes("cancel")
}
```

See the [classifier table](../../README.md#decision-classifiers) for Jev,
Gemini, OpenAI, llama.cpp and local MLX.

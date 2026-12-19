# roomkit-providers-jev

The TypeSafe Jev classifier for RoomKit. `JevClassifier` implements `Classifier`.
It sends a conversation state and all its named questions in one System One
request. A yes/no answer carries the probability of yes, a choice carries the
selected label and its probabilities, and a score carries the expected level
and each level's probability.

```rust
use roomkit_ai::classifiers::{Classifier, Question, Questions, SharedState, YesNoQuestion};
use roomkit_providers_jev::JevClassifier;
use serde_json::json;

async fn addressed() -> Result<f64, Box<dyn std::error::Error + Send + Sync>> {
    let jev = JevClassifier::new(None, Default::default())?;
    let state = SharedState::new(json!({"speaker": "Pat", "text": "Claude, can you help?"}));
    let questions = Questions::new();
    questions.insert("addressed", Question::YesNo(YesNoQuestion::new("Is Pat addressing Claude?")));
    jev.classify(&state, &questions).await?.yes("addressed")
}
```

Export `TYPESAFE_API_KEY` or pass a key to the constructor. The default model
is `jev-latest`. Override it with `TYPESAFE_DEFAULT_MODEL` or the classifier's
`model` option. The default deadline is three seconds for the whole call.
An application can share a `JevClient` between classifiers.

The [local voice agent](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/voice/voice_local_agent/main.rs) uses
Jev with `CLASSIFIER=jev`. The [TypeSafe API guide](https://docs.typesafe.ai/introduction/quickstart)
describes the questions and answers.

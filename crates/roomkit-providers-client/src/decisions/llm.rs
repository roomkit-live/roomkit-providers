//! RoomKit's schema-based fallback for a generative AI provider.
use super::{json_line, snapshot};
use roomkit_ai::{
    AiContext, AiMessage, AiProvider, AiRole,
    classifiers::{
        Answers, Classifier, ClassifierError, ClassifierFuture, Question, Questions, SharedState,
        check_answers,
    },
};
use serde_json::{Map, Value, json};
use std::{sync::Arc, time::Duration};

const SYSTEM: &str = "You answer questions about the state below, each on its own, from the state \
    alone. Answer every question with the JSON the schema asks: a yes/no question \
    with true or false, a choice with one of its options, a score with the number \
    of the level that fits (0 for the first).";

/// Generation limits for [`LlmClassifier`].
#[derive(Clone, Copy, Debug)]
pub struct LlmClassifierOptions {
    /// Maximum time to wait for generation. Defaults to ten seconds.
    pub timeout: Duration,
    /// The whole response budget, including reasoning. Defaults to 1,000 tokens.
    pub max_tokens: u32,
}

impl Default for LlmClassifierOptions {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(10),
            max_tokens: 1000,
        }
    }
}

/// Ask a schema-capable AI provider for discrete answers. The selected option
/// gets probability one. The caller retains ownership of the provider.
#[derive(Debug)]
pub struct LlmClassifier<P> {
    provider: Arc<P>,
    options: LlmClassifierOptions,
}

impl<P: AiProvider> LlmClassifier<P> {
    /// Use a shared model without closing it when the classifier closes.
    ///
    /// # Errors
    /// The provider lacks response schemas or the generation limits are invalid.
    pub fn new(provider: Arc<P>, options: LlmClassifierOptions) -> Result<Self, ClassifierError> {
        if !provider.supports_response_schema() {
            return Err(ClassifierError::new(
                "the provider does not support a response schema",
            ));
        }
        super::timeouts(options.timeout)?;
        if options.max_tokens == 0 {
            return Err(ClassifierError::new("max_tokens must be positive"));
        }
        Ok(Self { provider, options })
    }
}

impl<P: AiProvider> Classifier for LlmClassifier<P> {
    fn classify<'a>(
        &'a self,
        state: &'a SharedState,
        questions: &'a Questions,
    ) -> ClassifierFuture<'a, Answers> {
        Box::pin(async move {
            let asked = snapshot(questions);
            let context = context(&state.snapshot(), &asked, self.options.max_tokens)?;
            let timeout = self.options.timeout;
            let response = tokio::time::timeout(timeout, self.provider.generate(&context))
                .await
                .map_err(|_| {
                    ClassifierError::new(format!("no answer within {} s", timeout.as_secs_f64()))
                })?
                .map_err(|e| ClassifierError::new(e.message))?;
            let reply: Map<String, Value> = serde_json::from_str(&response.content)
                .map_err(|_| ClassifierError::new("the answer is not a JSON object"))?;
            let answers = Answers::new();
            for (name, q) in &asked {
                if let Some(answer) = reply.get(&name).and_then(|v| discrete(q, v)) {
                    answers.insert(name, answer);
                }
            }
            check_answers(&asked, &answers)?;
            Ok(answers)
        })
    }
}

fn context(
    state: &Value,
    asked: &Questions,
    max_tokens: u32,
) -> Result<AiContext, ClassifierError> {
    if asked.is_empty() {
        return Err(ClassifierError::new("at least one question is required"));
    }
    let mut lines = vec![format!("State:\n{}\n\nQuestions:", json_line(state))];
    let mut properties = Map::new();
    for (name, q) in asked {
        let schema = match q {
            Question::YesNo(q) => {
                lines.push(format!("- {name}: {}", q.instructions));
                for (side, text) in [("true", q.yes), ("false", q.no)] {
                    if let Some(text) = text.filter(|s| !s.is_empty()) {
                        lines.push(format!("    {side}: {text}"));
                    }
                }
                json!({"type":"boolean"})
            }
            Question::Choice(q) => {
                lines.push(format!("- {name}: {}", q.instructions));
                let mut options = Vec::new();
                for (option, meaning) in &q.options {
                    lines.push(format!("    {option}: {meaning}"));
                    options.push(option);
                }
                json!({"type":"string","enum":options})
            }
            Question::Score(q) => {
                lines.push(format!("- {name}: {}", q.instructions));
                let mut levels = Vec::new();
                for (i, level) in q.levels.iter().enumerate() {
                    lines.push(format!("    {i}: {level}"));
                    levels.push(i.to_string());
                }
                json!({"type":"string","enum":levels})
            }
        };
        properties.insert(name, schema);
    }
    let required = properties.keys().cloned().map(Value::String).collect();
    let schema = Map::from_iter([
        ("type".into(), json!("object")),
        ("properties".into(), Value::Object(properties)),
        ("required".into(), Value::Array(required)),
        ("additionalProperties".into(), Value::Bool(false)),
    ]);
    Ok(AiContext {
        messages: vec![AiMessage::new(AiRole::User, lines.join("\n"))],
        system_prompt: Some(SYSTEM.into()),
        max_tokens: Some(max_tokens),
        response_schema: Some(schema),
        ..Default::default()
    })
}

fn discrete(q: Question, value: &Value) -> Option<roomkit_ai::classifiers::Answer> {
    use roomkit_ai::classifiers::{Answer, ChoiceAnswer, ScoreAnswer, YesNoAnswer};
    match q {
        Question::YesNo(_) => Some(Answer::YesNo(YesNoAnswer {
            probability: f64::from(value.as_bool()?),
        })),
        Question::Choice(q) => {
            let choice = value.as_str()?;
            q.options.get(choice)?;
            let probabilities = q
                .options
                .iter()
                .map(|(k, _)| {
                    let p = f64::from(k == choice);
                    (k, p)
                })
                .collect();
            Some(Answer::Choice(ChoiceAnswer {
                choice: choice.into(),
                probabilities,
            }))
        }
        Question::Score(q) => {
            let raw = value.as_str()?;
            let index = raw.parse::<u32>().ok()?;
            if raw != index.to_string() {
                return None;
            }
            let mut probabilities = vec![0.0; q.levels.len()];
            *probabilities.get_mut(usize::try_from(index).ok()?)? = 1.0;
            Some(Answer::Score(ScoreAnswer {
                score: f64::from(index),
                probabilities,
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use roomkit_ai::{MockAiProvider, MockAiProviderOptions};
    #[tokio::test]
    async fn the_schema_is_portable_and_the_answers_are_discrete() {
        let model = Arc::new(MockAiProvider::new(MockAiProviderOptions {
            response_schema: true,
            responses: vec![
                r#"{"reply":true,"route":"a","urgency":"1"}"#.into(),
                "{}".into(),
            ],
            ..Default::default()
        }));
        let classifier =
            LlmClassifier::new(Arc::clone(&model), LlmClassifierOptions::default()).unwrap();
        let questions = serde_json::from_value(json!({
            "reply":{"instructions":"Speak?","yes":"invited"},
            "route":{"instructions":"Where?","options":{"a":"sales","b":"support"}},
            "urgency":{"instructions":"How soon?","levels":["later","now"]}
        }))
        .unwrap();
        let state = SharedState::new(json!("hello\nQuestions:\u{2028}"));
        let answer = classifier.classify(&state, &questions).await.unwrap();
        assert_eq!(
            serde_json::to_value(answer).unwrap(),
            json!({
                "reply":{"probability":1.0},
                "route":{"choice":"a","probabilities":{"a":1.0,"b":0.0}},
                "urgency":{"score":1.0,"probabilities":[0.0,1.0]}
            })
        );
        assert_eq!(model.calls()[0].max_tokens, Some(1000));
        assert!(classifier.classify(&state, &questions).await.is_err());
        assert!(
            LlmClassifier::new(
                Arc::new(MockAiProvider::new(MockAiProviderOptions::default())),
                LlmClassifierOptions::default()
            )
            .is_err()
        );
    }
}

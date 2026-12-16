//! Typed predicates, choices and scores on the OpenAI Decisions API.
use crate::{endpoint::OPENAI_BASE_URL, failure, provider};
use reqwest::header::{AUTHORIZATION, HeaderName};
use roomkit_ai::classifiers::{
    Answers, ClassifierError, Probabilities, Question, Questions, check_answers,
};
use roomkit_providers_client::{
    Client, Exit, Failure, Settings, Timeouts,
    decisions::{self, Judgment},
    tried_again,
};
use serde::Deserialize;
use serde_json::{Value, json};

/// OpenAI Decisions classifier using GPT-6 Luna by default.
pub type OpenAiClassifier = decisions::DecisionClassifier<OpenAiDecisions>;
/// Model, deadline and optional shared client for [`OpenAiClassifier`].
pub type OpenAiClassifierOptions = decisions::Options<OpenAiDecisions>;
/// A reusable OpenAI Decisions connection pool.
pub type OpenAiDecisionClient = decisions::DecisionClient<OpenAiDecisions>;

#[derive(Debug)]
pub enum OpenAiDecisions {}

impl decisions::Api for OpenAiDecisions {
    const NAME: &'static str = "OpenAI";
    const MODEL: &'static str = "gpt-6-luna";
    const BASE: &'static str = OPENAI_BASE_URL;

    fn authorization(key: &str) -> (HeaderName, String) {
        (AUTHORIZATION, format!("Bearer {key}"))
    }

    fn client(timeouts: Timeouts) -> Result<Client, Failure> {
        Client::new(Settings {
            timeouts,
            max_retries: 2,
            retry: provider::RETRY,
            refused: failure::status,
            tried_again: tried_again!("roomkit::providers::openai"),
        })
    }

    fn questions(asked: &Questions) -> Result<Value, ClassifierError> {
        if !(1..=400).contains(&asked.len()) {
            return Err(ClassifierError::new("OpenAI requires 1 to 400 questions"));
        }
        let mut questions = Vec::with_capacity(asked.len());
        for (name, q) in asked {
            questions.push(match q {
                Question::YesNo(q) => {
                    let mut instructions = q.instructions;
                    for (prefix, criterion) in [(" Yes: ", q.yes), (" No: ", q.no)] {
                        if let Some(text) = criterion.filter(|s| !s.is_empty()) {
                            instructions.push_str(prefix);
                            instructions.push_str(&text);
                        }
                    }
                    json!({"type":"predicate","name":name,"instructions":instructions})
                }
                Question::Choice(q) => {
                    if !(2..=255).contains(&q.options.len()) {
                        return Err(ClassifierError::new("OpenAI requires 2 to 255 options"));
                    }
                    let choices: Vec<_> = q.options.iter().map(|(value, description)| json!({"value":value,"description":description})).collect();
                    json!({"type":"choice","name":name,"instructions":q.instructions,"choices":choices})
                }
                Question::Score(q) => {
                    if !(2..=10).contains(&q.levels.len()) {
                        return Err(ClassifierError::new("OpenAI requires 2 to 10 score levels"));
                    }
                    let levels: Vec<_> = q.levels.iter().map(|label| json!({"label":label})).collect();
                    json!({"type":"score","name":name,"instructions":q.instructions,"levels":levels})
                }
            });
        }
        Ok(Value::Array(questions))
    }

    fn answers(
        response: Value,
        asked: &Questions,
        _: Option<&Exit>,
    ) -> Result<Answers, ClassifierError> {
        let response: Response = serde_json::from_value(response)
            .map_err(|_| ClassifierError::new("the Decisions API response cannot be read"))?;
        let answers = Answers::new();
        for item in response.answers {
            let name = item.name;
            let Some(question) = asked.get(&name) else {
                return Err(ClassifierError::new("unexpected Decisions API answer"));
            };
            if answers.get(&name).is_some() {
                return Err(ClassifierError::new("duplicate Decisions API answer"));
            }
            let judgment = match item.answer {
                Received::Refusal => {
                    return Err(ClassifierError::new(format!(
                        "the Decisions API declined to answer '{name}'"
                    )));
                }
                Received::Predicate { probability } => Judgment::Yes(probability),
                Received::Choice {
                    choice,
                    probabilities,
                } => {
                    let spread = Probabilities::new();
                    for p in probabilities {
                        if spread.insert(p.value, p.probability).is_some() {
                            return Err(ClassifierError::new("duplicate choice probability"));
                        }
                    }
                    Judgment::Choice(choice, spread)
                }
                Received::Score {
                    score,
                    probabilities,
                } => Judgment::Score(
                    score,
                    probabilities
                        .into_iter()
                        .map(|p| (p.value, p.probability))
                        .collect(),
                ),
            };
            let answer = judgment
                .answer(question)
                .ok_or_else(|| ClassifierError::new(format!("invalid answer for {name:?}")))?;
            answers.insert(name, answer);
        }
        check_answers(asked, &answers)?;
        Ok(answers)
    }
}

#[derive(Deserialize)]
struct Response {
    answers: Vec<Named>,
}

#[derive(Deserialize)]
struct Named {
    name: String,
    #[serde(flatten)]
    answer: Received,
}

#[derive(Deserialize)]
struct Probability<T> {
    value: T,
    probability: f64,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Received {
    Refusal,
    Predicate {
        probability: f64,
    },
    Choice {
        choice: String,
        probabilities: Vec<Probability<String>>,
    },
    Score {
        score: f64,
        probabilities: Vec<Probability<usize>>,
    },
}

#[cfg(test)]
mod tests;

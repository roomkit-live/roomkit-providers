//! Translate RoomKit's three question types to System One and back.
use roomkit_ai::classifiers::{
    Answer, Answers, ChoiceAnswer, ChoiceOptions, ClassifierError, Probabilities, Question,
    Questions, ScoreAnswer, YesNoAnswer, check_answers,
};
use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Serialize)]
struct Request<'a> {
    model: &'a str,
    state: &'a Value,
    #[serde(serialize_with = "write_questions")]
    questions: &'a Questions,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Asked {
    Noul {
        instructions: String,
        #[serde(skip_serializing_if = "BTreeMap::is_empty")]
        criteria: BTreeMap<&'static str, String>,
    },
    Choice {
        instructions: String,
        criteria: ChoiceOptions,
    },
    Score {
        instructions: String,
        criteria: Vec<String>,
    },
}

impl From<Question> for Asked {
    fn from(question: Question) -> Self {
        match question {
            Question::YesNo(q) => {
                let criteria = [("true", q.yes), ("false", q.no)]
                    .into_iter()
                    .filter_map(|(k, v)| Some((k, v?)))
                    .collect();
                Self::Noul {
                    instructions: q.instructions,
                    criteria,
                }
            }
            Question::Choice(q) => Self::Choice {
                instructions: q.instructions,
                criteria: q.options,
            },
            Question::Score(q) => Self::Score {
                instructions: q.instructions,
                criteria: q.levels,
            },
        }
    }
}

fn write_questions<S: Serializer>(asked: &Questions, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_map(asked.iter().map(|(name, q)| (name, Asked::from(q))))
}

pub(super) fn request(
    model: &str,
    state: &Value,
    questions: &Questions,
) -> Result<Vec<u8>, ClassifierError> {
    if questions.is_empty() {
        return Err(ClassifierError::new("at least one question is required"));
    }
    serde_json::to_vec(&Request {
        model,
        state,
        questions,
    })
    .map_err(|_| ClassifierError::new("invalid Jev request"))
}

#[derive(Deserialize)]
struct Response {
    answers: serde_json::Map<String, Value>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Received {
    Noul {
        noul: f64,
    },
    Choice {
        choice: String,
        probabilities: Probabilities,
    },
    Score {
        score: f64,
        probabilities: BTreeMap<String, f64>,
    },
}

pub(super) fn answers(body: &[u8], asked: &Questions) -> Result<Answers, ClassifierError> {
    let mut response: Response = serde_json::from_slice(body)
        .map_err(|_| ClassifierError::new("invalid Jev response: expected an answers object"))?;
    let answers = Answers::new();
    for (name, question) in asked {
        let Some(value) = response.answers.remove(&name) else {
            continue;
        };
        let received = serde_json::from_value(value)
            .map_err(|_| ClassifierError::new(format!("invalid Jev answer for {name:?}")))?;
        let answer = match (question, received) {
            (Question::YesNo(_), Received::Noul { noul }) => {
                Answer::YesNo(YesNoAnswer { probability: noul })
            }
            (
                Question::Choice(_),
                Received::Choice {
                    choice,
                    probabilities,
                },
            ) => Answer::Choice(ChoiceAnswer {
                choice,
                probabilities,
            }),
            (
                Question::Score(q),
                Received::Score {
                    score,
                    probabilities,
                },
            ) => Answer::Score(ScoreAnswer {
                score,
                probabilities: (0..q.levels.len())
                    .map(|i| {
                        probabilities
                            .get(&i.to_string())
                            .copied()
                            .unwrap_or_default()
                    })
                    .collect(),
            }),
            _ => continue,
        };
        answers.insert(name, answer);
    }
    check_answers(asked, &answers)?;
    Ok(answers)
}

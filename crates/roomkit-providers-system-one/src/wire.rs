//! Encode RoomKit's questions for one System One request.
use roomkit_ai::classifiers::{ChoiceOptions, ClassifierError, Question, Questions};
use serde::{Serialize, Serializer};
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

/// Encode a decision batch with a model identifier and a snapshot of the shared state.
///
/// # Errors
/// Returns an error for an empty batch or a value that cannot be serialized.
pub fn request(
    service: &str,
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
    .map_err(|_| ClassifierError::new(format!("invalid {service} request")))
}

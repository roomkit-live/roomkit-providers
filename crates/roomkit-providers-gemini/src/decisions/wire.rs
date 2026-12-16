//! The Decisions API uses JSON text for structured state and named descriptions
//! for yes/no criteria. Its response carries no model identifier.
use roomkit_ai::classifiers::{
    Answers, ClassifierError, Probabilities, Question, Questions, check_answers,
};
use roomkit_providers_client::decisions::Judgment;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

pub(super) fn questions(asked: &Questions) -> Result<Value, ClassifierError> {
    let mut encoded = Map::new();
    for (name, q) in asked {
        if !(1..=64).contains(&name.len())
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err(ClassifierError::new("invalid Gemini decision question key"));
        }
        let question = match q {
            Question::YesNo(q) => {
                let mut value = json!({"type":"noul", "instructions":q.instructions});
                let criteria: Map<_, _> =
                    [("true_description", &q.yes), ("false_description", &q.no)]
                        .into_iter()
                        .filter_map(|(k, s)| Some((k.to_owned(), Value::String(s.clone()?))))
                        .collect();
                if let Some(object) = value.as_object_mut().filter(|_| !criteria.is_empty()) {
                    object.insert("criteria".into(), Value::Object(criteria));
                }
                value
            }
            Question::Choice(q) => {
                if !(2..=255).contains(&q.options.len()) {
                    return Err(ClassifierError::new("Gemini requires 2 to 255 options"));
                }
                json!({"type":"choice", "instructions":q.instructions, "criteria":q.options})
            }
            Question::Score(q) => {
                if !(2..=255).contains(&q.levels.len()) || q.levels.iter().any(String::is_empty) {
                    return Err(ClassifierError::new(
                        "Gemini requires 2 to 255 nonempty score levels",
                    ));
                }
                json!({"type":"score", "instructions":q.instructions, "criteria":q.levels})
            }
        };
        encoded.insert(name, question);
    }
    if !(1..=1000).contains(&asked.len()) {
        return Err(ClassifierError::new("Gemini requires 1 to 1000 questions"));
    }
    Ok(Value::Object(encoded))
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
    #[serde(other)]
    Unknown,
}

impl Received {
    fn judgment(self) -> Option<Judgment> {
        match self {
            Self::Noul { noul } => Some(Judgment::Yes(noul)),
            Self::Choice {
                choice,
                probabilities,
            } => Some(Judgment::Choice(choice, probabilities)),
            Self::Score {
                score,
                probabilities,
            } => {
                let levels = probabilities
                    .into_iter()
                    .map(|(key, p)| {
                        let index = key.parse::<usize>().ok()?;
                        (index.to_string() == key).then_some((index, p))
                    })
                    .collect::<Option<_>>()?;
                Some(Judgment::Score(score, levels))
            }
            Self::Unknown => None,
        }
    }
}

pub(super) fn answers(mut response: Value, asked: &Questions) -> Result<Answers, ClassifierError> {
    let held = response
        .get_mut("answers")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| ClassifierError::new("invalid Decisions API response"))?;
    let answers = Answers::new();
    for (name, q) in asked {
        if let Some(value) = held.remove(&name) {
            let received: Received = serde_json::from_value(value)
                .map_err(|_| ClassifierError::new(format!("answer for {name:?} cannot be read")))?;
            if let Some(answer) = received.judgment().and_then(|j| j.answer(q)) {
                answers.insert(name, answer);
            }
        }
    }
    check_answers(asked, &answers)?;
    Ok(answers)
}

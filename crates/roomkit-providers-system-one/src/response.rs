//! Decode the System One response and return the requested RoomKit answers.
use roomkit_ai::classifiers::{
    Answer, Answers, ChoiceAnswer, ClassifierError, Probabilities, Question, Questions,
    ScoreAnswer, YesNoAnswer, check_answers,
};
use serde::{
    Deserialize, Deserializer,
    de::{DeserializeOwned, Error},
};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

fn envelope(body: &[u8]) -> Option<Map<String, Value>> {
    let mut object: Map<String, Value> = serde_json::from_slice(body).ok()?;
    object.get("model")?.as_str()?;
    let usage = object.get("usage")?.as_object()?;
    for field in ["input_tokens", "output_tokens"] {
        if usage
            .get(field)
            .is_some_and(|n| !n.is_null() && !n.is_i64() && !n.is_u64())
        {
            return None;
        }
    }
    match object.remove("answers") {
        Some(Value::Object(answers)) => Some(answers),
        None => Some(Map::new()),
        Some(_) => None,
    }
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
        #[serde(rename = "confidence")]
        _confidence: f64,
    },
    Score {
        score: f64,
        #[serde(deserialize_with = "levels")]
        probabilities: BTreeMap<String, f64>,
        #[serde(rename = "legend", deserialize_with = "legend")]
        _legend: (),
        #[serde(rename = "confidence")]
        _confidence: f64,
    },
    #[serde(other)]
    Unknown,
}

impl Received {
    fn answer(self, question: Question) -> Option<Answer> {
        match (question, self) {
            (Question::YesNo(_), Self::Noul { noul }) => {
                Some(Answer::YesNo(YesNoAnswer { probability: noul }))
            }
            (
                Question::Choice(_),
                Self::Choice {
                    choice,
                    probabilities,
                    ..
                },
            ) => Some(Answer::Choice(ChoiceAnswer {
                choice,
                probabilities,
            })),
            (
                Question::Score(q),
                Self::Score {
                    score,
                    probabilities,
                    ..
                },
            ) => Some(Answer::Score(ScoreAnswer {
                score,
                probabilities: (0..q.levels.len())
                    .map(|i| {
                        probabilities
                            .get(&i.to_string())
                            .copied()
                            .unwrap_or_default()
                    })
                    .collect(),
            })),
            _ => None,
        }
    }
}

// On the JSON wire, integer levels are object keys. Normalize numeric aliases
// before looking up a level so that "01" and "1" refer to the same probability.
fn level_key(key: &str) -> Option<String> {
    let key = key.trim();
    let unsigned = key.strip_prefix(['-', '+']).unwrap_or(key);
    let digits = if let Some((digits, fraction)) = unsigned.split_once('.') {
        if fraction.is_empty() || !fraction.bytes().all(|c| c == b'0') {
            return None;
        }
        digits
    } else {
        unsigned
    };
    if !digits
        .split('_')
        .all(|part| !part.is_empty() && part.bytes().all(|c| c.is_ascii_digit()))
    {
        return None;
    }
    let digits = digits.replace('_', "");
    let digits = digits.trim_start_matches('0');
    Some(if digits.is_empty() {
        "0".into()
    } else if key.starts_with('-') {
        format!("-{digits}")
    } else {
        digits.into()
    })
}

fn levels<'de, D: Deserializer<'de>, T: DeserializeOwned>(
    input: D,
) -> Result<BTreeMap<String, T>, D::Error> {
    Map::<String, Value>::deserialize(input)?
        .into_iter()
        .map(|(key, value)| {
            let key = level_key(&key).ok_or_else(|| D::Error::custom("invalid score level"))?;
            Ok((
                key,
                serde_json::from_value(value).map_err(D::Error::custom)?,
            ))
        })
        .collect()
}

fn legend<'de, D: Deserializer<'de>>(input: D) -> Result<(), D::Error> {
    let entries: BTreeMap<String, Value> = levels(input)?;
    if entries
        .values()
        .all(|v| v.is_string() || v.is_object() || v.is_array())
    {
        Ok(())
    } else {
        Err(D::Error::custom("invalid score description"))
    }
}

/// Decode the response envelope and validate each answer against its requested type.
///
/// # Errors
/// Returns a classifier error when the message does not satisfy the protocol.
pub fn answers(service: &str, body: &[u8], asked: &Questions) -> Result<Answers, ClassifierError> {
    let response = envelope(body)
        .ok_or_else(|| ClassifierError::new(format!("invalid {service} response envelope")))?;
    let mut decoded = BTreeMap::new();
    for (name, value) in response {
        let received: Received = serde_json::from_value(value).map_err(|_| {
            if asked.get(&name).is_some() {
                ClassifierError::new(format!("invalid {service} answer for {name:?}"))
            } else {
                ClassifierError::new(format!("invalid extra {service} answer"))
            }
        })?;
        decoded.insert(name, received);
    }
    let answers: Answers = asked
        .iter()
        .filter_map(|(name, q)| {
            let answer = decoded.remove(&name)?.answer(q)?;
            Some((name, answer))
        })
        .collect();
    check_answers(asked, &answers)?;
    Ok(answers)
}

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
        // Some compatible servers return the probabilities alone. RoomKit
        // already has the descriptions in the question.
        #[serde(default, rename = "legend", deserialize_with = "legend")]
        has_legend: bool,
        #[serde(rename = "confidence")]
        _confidence: f64,
    },
    #[serde(other)]
    Unknown,
}

impl Received {
    fn answer(self, question: Question, compatible: bool) -> Option<Answer> {
        match (question, self) {
            (Question::YesNo(_), Self::Noul { noul }) if !compatible || probability(noul) => {
                Some(Answer::YesNo(YesNoAnswer { probability: noul }))
            }
            (
                Question::Choice(q),
                Self::Choice {
                    choice,
                    probabilities,
                    ..
                },
            ) if !compatible
                || (q.options.get(&choice).is_some()
                    && probabilities.iter().all(|(_, p)| probability(p))) =>
            {
                Some(Answer::Choice(ChoiceAnswer {
                    choice,
                    probabilities,
                }))
            }
            (
                Question::Score(q),
                Self::Score {
                    score,
                    probabilities,
                    ..
                },
            ) => {
                let levels: Vec<_> = (0..q.levels.len())
                    .map(|i| {
                        probabilities
                            .get(&i.to_string())
                            .copied()
                            .unwrap_or_default()
                    })
                    .collect();
                let score = if compatible {
                    if !probabilities.values().copied().all(probability) {
                        return None;
                    }
                    expected_level(&levels, score)
                } else {
                    score
                };
                Some(Answer::Score(ScoreAnswer {
                    score,
                    probabilities: levels,
                }))
            }
            _ => None,
        }
    }
}

fn probability(value: f64) -> bool {
    (0.0..=1.0).contains(&value)
}

// Some servers report the most likely level. RoomKit uses the expected
// level whenever the server supplied probabilities to weigh.
fn expected_level(levels: &[f64], reported: f64) -> f64 {
    let total: f64 = levels.iter().sum();
    if total <= 0.0 {
        return reported;
    }
    let weighted: f64 = levels
        .iter()
        .zip(0_u32..)
        .map(|(p, i)| p * f64::from(i))
        .sum();
    weighted / total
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

fn legend<'de, D: Deserializer<'de>>(input: D) -> Result<bool, D::Error> {
    let entries: BTreeMap<String, Value> = levels(input)?;
    if entries
        .values()
        .all(|v| v.is_string() || v.is_object() || v.is_array())
    {
        Ok(true)
    } else {
        Err(D::Error::custom("invalid score description"))
    }
}

/// Decode the response envelope and validate each answer against its requested type.
///
/// # Errors
/// Returns a classifier error when the message does not satisfy the protocol.
pub fn answers(service: &str, body: &[u8], asked: &Questions) -> Result<Answers, ClassifierError> {
    decode(service, body, asked, false)
}

fn decode(
    service: &str,
    body: &[u8],
    asked: &Questions,
    compatible: bool,
) -> Result<Answers, ClassifierError> {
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
        if !compatible
            && matches!(
                received,
                Received::Score {
                    has_legend: false,
                    ..
                }
            )
        {
            return Err(ClassifierError::new(format!(
                "missing {service} score legend"
            )));
        }
        decoded.insert(name, received);
    }
    let answers: Answers = asked
        .iter()
        .filter_map(|(name, q)| {
            let answer = decoded.remove(&name)?.answer(q, compatible)?;
            Some((name, answer))
        })
        .collect();
    check_answers(asked, &answers)?;
    Ok(answers)
}

/// Decode a compatible server's answers. Some servers return the most
/// likely level as `score`. RoomKit needs the probability-weighted level.
///
/// # Errors
/// Returns a classifier error for an unreadable response or an unknown choice.
pub fn expected_answers(
    service: &str,
    body: &[u8],
    asked: &Questions,
) -> Result<Answers, ClassifierError> {
    decode(service, body, asked, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_compatible_server_can_omit_the_legend_but_cannot_send_invalid_probabilities() {
        let asked = serde_json::from_value(json!({
            "urgency": {"instructions": "How soon?", "levels": ["later", "now"]}
        }))
        .unwrap();
        let response = |p: f64| {
            serde_json::to_vec(&json!({
                "model": "nvidia/NVIDIA-Nemotron-3.5-Decision-8B-BF16",
                "usage": {"prompt_tokens": 35, "completion_tokens": 0},
                "answers": {"urgency": {"type":"score","confidence":0.8,"score":1,
                    "probabilities":{"0":0.2,"1":p}}}
            }))
            .unwrap()
        };
        assert!(answers("Jev", &response(0.8), &asked).is_err());
        let batch = expected_answers("System One", &response(0.8), &asked).unwrap();
        assert!((batch.score("urgency").unwrap() - 0.8).abs() < 1e-10);
        assert!(expected_answers("System One", &response(1.2), &asked).is_err());
    }
}

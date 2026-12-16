use super::*;
use roomkit_ai::classifiers::{ChoiceQuestion, Question, ScoreQuestion, YesNoQuestion};
use roomkit_ai::classifiers::{Classifier, SharedState};
use roomkit_providers_client::harness::{
    fake::{Fake, Reply},
    let_pass,
};
use serde_json::json;
use std::{sync::Arc, time::Duration};

fn fixture() -> Value {
    serde_json::from_str(include_str!("../../tests/fixtures/python_decisions.json")).unwrap()
}

fn questions() -> Questions {
    let options = [("move", "reschedule".into()), ("cancel", "cancel".into())]
        .into_iter()
        .collect();
    [
        (
            "addressed",
            Question::YesNo(YesNoQuestion::new("Is this addressed to Nova?")),
        ),
        (
            "finished",
            Question::YesNo(YesNoQuestion {
                instructions: "Is this complete?".into(),
                yes: Some("a full thought".into()),
                no: Some("cut off".into()),
            }),
        ),
        (
            "intent",
            Question::Choice(ChoiceQuestion::new("What is the intent?", options).unwrap()),
        ),
        (
            "urgency",
            Question::Score(
                ScoreQuestion::new(
                    "How urgent?",
                    ["can wait", "soon", "now"].map(str::to_owned).into(),
                )
                .unwrap(),
            ),
        ),
    ]
    .into_iter()
    .collect()
}

fn classifier(fake: &Fake, key: &str, mut options: GeminiClassifierOptions) -> GeminiClassifier {
    let mut client = GeminiDecisionClient::new(key, options.timeout).unwrap();
    assert!(client.point_at(fake.address));
    options.client = Some(Arc::new(client));
    GeminiClassifier::new(None, options).unwrap()
}

#[tokio::test]
async fn one_batch_matches_the_python_sdk_on_both_sides() {
    let case = fixture();
    let fake = Fake::serving(vec![Reply::json(200, case["response"].to_string())]).await;
    let key = fake.address.to_string();
    let provider = classifier(&fake, &key, GeminiClassifierOptions::default());
    let answers = provider
        .classify(&SharedState::new(case["state"].clone()), &questions())
        .await
        .unwrap();
    assert_eq!(serde_json::to_value(answers).unwrap(), case["answers"]);
    let seen = fake.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].method, "POST");
    assert_eq!(seen[0].target, case["path"]);
    assert_eq!(seen[0].headers[KEY_HEADER], key);
    assert_eq!(seen[0].headers["content-type"], "application/json");
    assert_eq!(
        serde_json::from_slice::<Value>(&seen[0].body).unwrap(),
        case["request"]
    );
}

#[tokio::test]
async fn media_is_explicit_and_a_shared_client_survives_close() {
    let fake = Fake::serving(vec![Reply::json(200, fixture()["response"].to_string()); 3]).await;
    let options = GeminiClassifierOptions {
        model: "gemini-decision-1".into(),
        ..Default::default()
    };
    let provider = classifier(&fake, &fake.address.to_string(), options);
    provider.close().await.unwrap();
    let blocks = [
        json!({"type":"text","text":"Call:"}),
        json!({"type":"audio","mime_type":"audio/wav","data":"YQ=="}),
    ];
    let questions = questions();
    provider
        .classify(&SharedState::new(json!("Bonjour !")), &questions)
        .await
        .unwrap();
    provider
        .classify(&SharedState::new(json!(blocks)), &questions)
        .await
        .unwrap();
    provider
        .classify_content(&blocks, &questions)
        .await
        .unwrap();
    let requests: Vec<Value> = fake
        .seen()
        .iter()
        .map(|r| serde_json::from_slice(&r.body).unwrap())
        .collect();
    assert_eq!(requests[0]["model"], "gemini-decision-1");
    assert_eq!(requests[0]["input"], "Bonjour !");
    assert_eq!(
        serde_json::from_str::<Value>(requests[1]["input"].as_str().unwrap()).unwrap(),
        json!(blocks)
    );
    assert_eq!(requests[2]["input"], json!(blocks));
}

#[test]
fn a_response_is_checked_against_the_original_options_and_questions() {
    let questions = questions();
    let asked = decisions::snapshot(&questions);
    let Some(Question::Choice(choice)) = questions.get("intent") else {
        panic!()
    };
    choice.options.remove("move");
    questions.remove("intent");
    let result = wire::answers(fixture()["response"].clone(), &asked).unwrap();
    assert_eq!(result.choice("intent").unwrap(), "move");
}

#[test]
fn invalid_or_missing_judgments_fail_the_entire_batch() {
    for (field, replacement) in [
        ("addressed", json!({"type":"noul","noul":null})),
        ("addressed", json!({"type":"noul","noul":1.1})),
        (
            "intent",
            json!({"type":"choice","choice":"other","probabilities":{"other":1}}),
        ),
        ("urgency", json!({"type":"noul","noul":0.8})),
        (
            "urgency",
            json!({"type":"score","score":3,"probabilities":{"2":1}}),
        ),
        (
            "urgency",
            json!({"type":"score","score":1,"probabilities":{"3":1}}),
        ),
        ("urgency", Value::Null),
    ] {
        let mut response = fixture()["response"].clone();
        if replacement.is_null() {
            response["answers"].as_object_mut().unwrap().remove(field);
        } else {
            response["answers"][field] = replacement;
        }
        assert!(
            wire::answers(response, &questions())
                .unwrap_err()
                .to_string()
                .contains(field)
        );
    }
}

#[tokio::test]
async fn refusals_are_final_and_do_not_expose_the_key() {
    let key = format!("credential-{}", std::process::id());
    for status in [400, 429, 503, 200] {
        let response = if status == 200 {
            json!({"prompt_feedback":{"block_reason":format!("safety {key}")}})
        } else {
            json!({"error":{"message":format!("denied {key}")}})
        };
        let fake = Fake::serving(vec![Reply::json(status, response.to_string())]).await;
        let provider = classifier(&fake, &key, GeminiClassifierOptions::default());
        let error = provider
            .classify(&SharedState::new(json!("input")), &questions())
            .await
            .unwrap_err();
        assert!(error.is::<ClassifierError>());
        let message = error.to_string();
        if status == 200 {
            assert!(message.contains("blocked the input: safety"));
        } else {
            assert!(message.contains(&format!("HTTP {status}: denied")));
        }
        assert!(!message.contains(&key));
        assert!(!format!("{provider:?}").contains(&key));
        assert_eq!(fake.seen().len(), 1);
    }
}

#[tokio::test]
async fn a_silent_server_cannot_hold_the_call_open() {
    let fake = Fake::serving(vec![Reply::Silent]).await;
    let provider = classifier(
        &fake,
        &fake.address.to_string(),
        GeminiClassifierOptions::default(),
    );
    let asked = questions();
    let state = SharedState::new(json!("input"));
    let (result, ()) = tokio::join!(provider.classify(&state, &asked), async {
        fake.silent().await;
        let_pass(Duration::from_secs(4)).await;
    });
    assert_eq!(result.unwrap_err().to_string(), "no answer within 3 s");
    fake.closed().await;
}

#[tokio::test]
async fn invalid_configuration_empty_questions_and_closed_clients_never_send() {
    for key in [None, Some(""), Some("bad\nheader")] {
        assert!(GeminiClassifier::new(key, GeminiClassifierOptions::default()).is_err());
    }
    let fake = Fake::serving(vec![]).await;
    let key = fake.address.to_string();
    assert!(GeminiDecisionClient::new(&key, Duration::ZERO).is_err());
    let shared = classifier(&fake, &key, GeminiClassifierOptions::default());
    let state = SharedState::new(json!("input"));
    assert!(shared.classify(&state, &Questions::new()).await.is_err());
    assert!(shared.classify_content(&[], &questions()).await.is_err());
    let owned = GeminiClassifier::new(Some(&key), GeminiClassifierOptions::default()).unwrap();
    owned.close().await.unwrap();
    owned.close().await.unwrap();
    assert_eq!(
        owned
            .classify(&state, &questions())
            .await
            .unwrap_err()
            .to_string(),
        "Gemini classifier is closed"
    );
    assert!(fake.seen().is_empty());
}

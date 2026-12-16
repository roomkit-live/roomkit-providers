use super::*;
use roomkit_ai::classifiers::{Classifier, SharedState};
use roomkit_providers_client::{
    decisions::Api,
    harness::fake::{Fake, Reply},
};
use std::sync::Arc;

fn fixture() -> Value {
    serde_json::from_str(include_str!("../../tests/fixtures/python_decisions.json")).unwrap()
}

fn questions() -> Questions {
    serde_json::from_value(json!({
        "finished":{"instructions":"Is this complete?","yes":"a full thought","no":"cut off"},
        "intent":{"instructions":"What is the intent?","options":{"move":"reschedule","cancel":"cancel"}},
        "urgency":{"instructions":"How urgent?","levels":["can wait","soon","now"]}
    })).unwrap()
}

fn provider(fake: &Fake, key: &str) -> OpenAiClassifier {
    let mut options = OpenAiClassifierOptions::default();
    let mut client = OpenAiDecisionClient::new(key, options.timeout).unwrap();
    assert!(client.point_at(fake.address));
    options.client = Some(Arc::new(client));
    OpenAiClassifier::new(None, options).unwrap()
}

#[tokio::test]
async fn matches_roomkit_and_the_sdk_on_both_sides() {
    let case = fixture();
    let fake = Fake::serving(vec![Reply::json(200, case["response"].to_string())]).await;
    let key = fake.address.to_string();
    let classifier = provider(&fake, &key);
    let answers = classifier
        .classify(&SharedState::new(case["state"].clone()), &questions())
        .await
        .unwrap();
    assert_eq!(serde_json::to_value(answers).unwrap(), case["answers"]);
    let seen = fake.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].method, "POST");
    assert_eq!(seen[0].target, "/v1/decisions");
    assert_eq!(seen[0].headers["authorization"], format!("Bearer {key}"));
    assert_eq!(
        serde_json::from_slice::<Value>(&seen[0].body).unwrap(),
        case["request"]
    );
}

#[test]
fn refusal_missing_duplicate_and_malformed_answers_fail_the_batch() {
    let case = fixture();
    let mut payload = case["response"].clone();
    let asked = questions();
    for replacement in [
        json!({"type":"refusal","name":"intent"}),
        json!({"type":"predicate","name":"intent","probability":0.9}),
        json!({"type":"choice","name":"intent","choice":"other","probabilities":[{"value":"other","probability":1}]}),
        json!({"type":"predicate","name":"finished","probability":0.1}),
        Value::Null,
    ] {
        payload["answers"][1] = replacement;
        assert!(OpenAiDecisions::answers(payload.clone(), &asked, None).is_err());
    }
    payload["answers"].as_array_mut().unwrap().remove(1);
    assert!(
        OpenAiDecisions::answers(payload, &asked, None)
            .unwrap_err()
            .to_string()
            .contains("intent")
    );
}

#[tokio::test]
async fn failures_redact_the_bearer_and_keep_the_status() {
    let key = format!("credential-{}", std::process::id());
    let fake = Fake::serving(vec![Reply::json(
        403,
        json!({"detail": format!("not enabled for {key}")}).to_string(),
    )])
    .await;
    let classifier = provider(&fake, &key);
    let error = classifier
        .classify(&SharedState::new(json!("text")), &questions())
        .await
        .unwrap_err();
    assert!(error.is::<ClassifierError>());
    assert!(error.to_string().contains("403") && error.to_string().contains("not enabled"));
    assert!(!error.to_string().contains(&key));
    assert!(!format!("{classifier:?}").contains(&key));
}

#[tokio::test]
async fn native_messages_preserve_images_and_the_order_of_questions() {
    let case = fixture();
    let fake = Fake::serving(vec![Reply::json(200, case["response"].to_string())]).await;
    let classifier = provider(&fake, &fake.address.to_string());
    let input = [json!({"role":"user","content":[
        {"type":"input_text","text":"Reschedule this meeting."},
        {"type":"input_image","image_url":"data:image/png;base64,YQ=="}
    ]})];
    classifier
        .classify_content(&input, &questions())
        .await
        .unwrap();
    let seen = fake.seen();
    let body: Value = serde_json::from_slice(&seen[0].body).unwrap();
    assert_eq!(body["input"], json!(input));
    assert_eq!(body["questions"], case["request"]["questions"]);
}

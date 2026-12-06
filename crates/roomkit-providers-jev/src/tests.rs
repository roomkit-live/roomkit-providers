use super::*;
use roomkit_ai::classifiers::{ChoiceQuestion, Question, ScoreQuestion, YesNoQuestion};
use roomkit_providers_client::harness::{
    fake::{Fake, Reply},
    let_pass,
};
use serde_json::{Value, json};

const TIMEOUT: Duration = Duration::from_secs(3);

fn fixture() -> Value {
    serde_json::from_str(include_str!("../tests/fixtures/python.json")).unwrap()
}

fn questions() -> Questions {
    let mut finished = YesNoQuestion::new("Is the thought complete?");
    finished.yes = Some("a full thought".into());
    [
        (
            "addressed",
            Question::YesNo(YesNoQuestion::new("Is this addressed to Claude?")),
        ),
        ("finished", Question::YesNo(finished)),
        (
            "intent",
            Question::Choice(
                ChoiceQuestion::new(
                    "What is the intent?",
                    [
                        ("schedule", "set a time".to_owned()),
                        ("cancel", "cancel".to_owned()),
                    ]
                    .into_iter()
                    .collect(),
                )
                .unwrap(),
            ),
        ),
        (
            "urgency",
            Question::Score(
                ScoreQuestion::new(
                    "How urgent?",
                    ["can wait", "soon", "now"].map(str::to_owned).to_vec(),
                )
                .unwrap(),
            ),
        ),
    ]
    .into_iter()
    .collect()
}

fn shared(fake: &Fake, key: &str, model: Option<String>) -> JevClassifier {
    let mut client = JevClient::new(Some(key), Some("client-model".into()), TIMEOUT).unwrap();
    client.point_at(fake.address);
    JevClassifier::new(
        None,
        JevClassifierOptions {
            model,
            client: Some(Arc::new(client)),
            ..Default::default()
        },
    )
    .unwrap()
}

#[tokio::test]
async fn one_request_matches_python_and_keeps_the_probabilities() {
    let case = fixture();
    let fake = Fake::serving(vec![Reply::json(200, case["response"].to_string())]).await;
    let key = fake.address.to_string();
    let classifier = shared(&fake, &key, Some("test-model".into()));
    let state = SharedState::new(case["request"]["state"].clone());
    let answers = classifier.classify(&state, &questions()).await.unwrap();
    assert_eq!(serde_json::to_value(answers).unwrap(), case["answers"]);
    let seen = fake.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].method, "POST");
    assert_eq!(seen[0].target, "/v1/systemone");
    assert_eq!(seen[0].headers["authorization"], format!("Bearer {key}"));
    assert_eq!(
        serde_json::from_slice::<Value>(&seen[0].body).unwrap(),
        case["request"]
    );
}

#[tokio::test]
async fn refuses_missing_mistyped_and_malformed_answers() {
    let case = fixture();
    for replacement in [
        Value::Null,
        json!({"type":"noul","noul":0.5}),
        json!({"type":"score","score":"bad","probabilities":{}}),
    ] {
        let mut response = case["response"].clone();
        let answers = response["answers"].as_object_mut().unwrap();
        if replacement.is_null() {
            answers.remove("urgency");
        } else {
            answers.insert("urgency".into(), replacement);
        }
        let fake = Fake::serving(vec![Reply::json(200, response.to_string())]).await;
        let classifier = shared(&fake, &fake.address.to_string(), None);
        let error = classifier
            .classify(&SharedState::new(json!("text")), &questions())
            .await
            .unwrap_err();
        assert!(error.is::<ClassifierError>());
        assert!(error.to_string().contains("urgency"));
    }
}

#[tokio::test]
async fn refusal_is_final_and_masks_credentials_echoed_by_the_server() {
    use roomkit_providers_client::harness::fake::Door;
    let door = Door::open().await;
    let key = format!("test-{}", std::process::id());
    let fake = Fake::behind(
        &door,
        vec![Reply::json(
            401,
            json!({"detail":format!("invalid token {key}")}).to_string(),
        )],
    );
    let classifier = shared(&fake, &key, None);
    let error = classifier
        .classify(&SharedState::new(json!("text")), &questions())
        .await
        .unwrap_err();
    assert!(error.is::<ClassifierError>());
    let diagnostic = error.to_string();
    assert!(diagnostic.contains("401") && diagnostic.contains("invalid token"));
    assert!(!diagnostic.contains(&key));
    assert!(!format!("{classifier:?}").contains(&key));
    assert_eq!(fake.seen().len(), 1);
}

#[tokio::test]
async fn whole_call_deadline_also_bounds_the_wait_before_retrying() {
    use roomkit_providers_client::harness::fake::Body;
    let fake = Fake::serving(vec![Reply::Answer {
        status: 429,
        headers: vec![("retry-after".into(), "20".into())],
        body: Body::Whole(Vec::new()),
    }])
    .await;
    let classifier = shared(&fake, &fake.address.to_string(), None);
    let state = SharedState::new(json!("text"));
    let asked = questions();
    let (error, ()) = tokio::join!(classifier.classify(&state, &asked), async {
        fake.received().await;
        let_pass(TIMEOUT + Duration::from_millis(1)).await;
    });
    assert_eq!(error.unwrap_err().to_string(), "no answer within 3 s");
    assert_eq!(fake.seen().len(), 1);
}

#[tokio::test]
async fn close_releases_only_an_owned_client() {
    let case = fixture();
    let fake = Fake::serving(vec![Reply::json(200, case["response"].to_string())]).await;
    let key = fake.address.to_string();
    let borrowed = shared(&fake, &key, Some(String::new()));
    borrowed.close().await.unwrap();
    let state = SharedState::new(json!("text"));
    borrowed.classify(&state, &questions()).await.unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&fake.seen()[0].body).unwrap()["model"],
        "client-model"
    );
    let owned = JevClassifier::new(Some(&key), JevClassifierOptions::default()).unwrap();
    owned.close().await.unwrap();
    owned.close().await.unwrap();
    assert_eq!(
        owned
            .classify(&state, &questions())
            .await
            .unwrap_err()
            .to_string(),
        "Jev classifier is closed"
    );
}

#[tokio::test]
async fn a_transient_refusal_retries_the_same_questions() {
    use roomkit_providers_client::harness::fake::Body;
    let case = fixture();
    let fake = Fake::serving(vec![
        Reply::Answer {
            status: 503,
            headers: vec![("retry-after-ms".into(), "0".into())],
            body: Body::Whole(Vec::new()),
        },
        Reply::json(200, case["response"].to_string()),
    ])
    .await;
    let classifier = shared(&fake, &fake.address.to_string(), None);
    classifier
        .classify(&SharedState::new(json!("text")), &questions())
        .await
        .unwrap();
    let seen = fake.seen();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].body, seen[1].body);
    assert!(!seen[0].headers.contains_key("x-typesafe-retry-count"));
    assert_eq!(seen[1].headers["x-typesafe-retry-count"], "1");
}

#[tokio::test]
async fn a_short_credential_cannot_be_echoed_in_a_diagnostic() {
    let key = format!("{:x}", std::process::id());
    let fake = Fake::serving(vec![Reply::json(
        403,
        json!({"detail": format!("credential={key}")}).to_string(),
    )])
    .await;
    let classifier = shared(&fake, &key, None);
    let error = classifier
        .classify(&SharedState::new(json!("text")), &questions())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("403"));
    assert!(!error.to_string().contains("credential="));
}

#[test]
fn score_keys_and_required_fields_follow_the_python_sdk() {
    let response = fixture()["response"].clone();
    let mut alias = response.clone();
    alias["answers"]["urgency"]["probabilities"] = json!({"01":1.0});
    let decode =
        |value: &Value| protocol::answers("Jev", &serde_json::to_vec(value).unwrap(), &questions());
    let answers = decode(&alias).unwrap();
    assert_eq!(
        serde_json::to_value(answers.get("urgency").unwrap()).unwrap()["probabilities"],
        json!([0.0, 1.0, 0.0])
    );
    for (parent, field) in [
        ("", "usage"),
        ("", "model"),
        ("/answers/urgency", "legend"),
        ("/answers/intent", "confidence"),
    ] {
        let mut invalid = response.clone();
        invalid
            .pointer_mut(parent)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove(field);
        assert!(decode(&invalid).is_err(), "accepted missing {field}");
    }
    for field in ["probabilities", "legend"] {
        let mut invalid = response.clone();
        invalid["answers"]["urgency"][field] = json!({"soon":1.0});
        assert!(decode(&invalid).is_err());
    }
}

#[tokio::test]
async fn service_validation_error_names_the_invalid_field() {
    let details = json!({"detail":[{"loc":["body","state",0],"msg":"field required"}]});
    let fake = Fake::serving(vec![Reply::json(422, details.to_string())]).await;
    let classifier = shared(&fake, &fake.address.to_string(), None);
    let error = classifier
        .classify(&SharedState::new(json!("text")), &questions())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("state.0: field required"));
}

#[tokio::test]
async fn a_malformed_extra_answer_does_not_echo_its_server_supplied_name() {
    let key = format!("credential-{}", std::process::id());
    let mut response = fixture()["response"].clone();
    response["answers"][&key] = json!({"type":"noul"});
    let fake = Fake::serving(vec![Reply::json(200, response.to_string())]).await;
    let classifier = shared(&fake, &key, None);
    let error = classifier
        .classify(&SharedState::new(json!("state")), &questions())
        .await
        .unwrap_err();
    assert!(error.is::<ClassifierError>());
    assert!(!error.to_string().contains(&key));
}

#[test]
fn envelopes_and_usage_must_be_objects() {
    let valid = fixture()["response"].clone();
    let array = json!([valid["model"], valid["usage"], valid["answers"]]);
    let mut bad_usage = valid;
    bad_usage["usage"] = json!([12, 5]);
    for invalid in [array, bad_usage] {
        assert!(
            protocol::answers("Jev", &serde_json::to_vec(&invalid).unwrap(), &questions()).is_err()
        );
    }
}

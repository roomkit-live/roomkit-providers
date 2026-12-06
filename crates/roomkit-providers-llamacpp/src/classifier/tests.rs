use super::*;
use axum::{Json, Router, http::HeaderMap, routing::post};
use roomkit_ai::classifiers::{Answer, Question, YesNoQuestion};
use serde_json::{Value, json};
use tokio::net::TcpListener;

fn questions() -> Questions {
    [(
        "reply",
        Question::YesNo(YesNoQuestion::new("Does the caller want an answer now?")),
    )]
    .into_iter()
    .collect()
}

#[tokio::test]
async fn a_served_decision_uses_its_alias_and_preserves_the_probability() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let route = post(|headers: HeaderMap, Json(body): Json<Value>| async move {
        assert!(!headers.contains_key("authorization"));
        assert_eq!(body["model"], "decision");
        assert_eq!(body["state"], json!({"latest":"Listen."}));
        assert_eq!(body["questions"]["reply"]["type"], "noul");
        Json(
            json!({"model":"decision","usage":{},"answers":{"reply":{"type":"noul","noul":0.125}}}),
        )
    });
    let task = tokio::spawn(async move {
        axum::serve(listener, Router::new().route("/v1/systemone", route))
            .await
            .unwrap();
    });
    let model = LlamaCppClassifier::connect(&base, "decision").unwrap();
    let state = SharedState::new(json!({"latest":"Listen."}));
    let query = questions();
    let results = model.classify(&state, &query).await.unwrap();
    let Some(Answer::YesNo(answer)) = results.get("reply") else {
        panic!("missing yes/no answer")
    };
    assert_eq!(answer.probability, 0.125);
    model.close().await.unwrap();
    assert!(model.classify(&state, &query).await.is_ok());
    task.abort();
}

#[tokio::test]
#[ignore = "loads the local System One model selected with CLASSIFIER_MODEL"]
async fn managed_decision_distinguishes_a_request_from_a_request_for_silence() {
    let model = LlamaCppClassifier::new(LlamaCppConfig::new(
        std::env::var("CLASSIFIER_MODEL").unwrap(),
    ))
    .unwrap();
    for (text, expected) in [
        ("Just listen. Do not answer.", false),
        ("Assistant, what time is it? Please answer.", true),
    ] {
        let answers = model
            .classify(
                &SharedState::new(json!({"latest_message":text})),
                &questions(),
            )
            .await
            .unwrap();
        let Some(Answer::YesNo(answer)) = answers.get("reply") else {
            panic!("missing yes/no answer")
        };
        println!("reply={:.3} expected={expected}", answer.probability);
        assert_eq!(answer.probability >= 0.5, expected);
    }
    model.close().await.unwrap();
}

#[test]
fn managed_decisions_use_the_configured_request_timeout() {
    let mut config = LlamaCppConfig::new("model.gguf");
    config.timeout = Duration::from_millis(800);
    let model = LlamaCppClassifier::new(config).unwrap();
    assert_eq!(model.timeout, Duration::from_millis(800));
}

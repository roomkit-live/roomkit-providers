//! Check all three question types without a microphone or a reply model.
//! The default uses a local System One fixture. Only `--live` reads the
//! provider settings and sends the two sample messages to that provider.
#![expect(clippy::print_stdout, reason = "show the decisions and elapsed time")]

#[path = "shared/voice_classifier.rs"]
mod classifier;

use axum::{Json, Router, http::StatusCode, routing::post};
use roomkit::ChannelError;
use roomkit_ai::classifiers::{Classifier, Questions, SharedState};
use roomkit_providers_llamacpp::LlamaCppClassifier;
use serde_json::{Value, json};
use shared::Checks;
use std::{env, process::ExitCode, sync::Arc, time::Instant};
use tokio::net::TcpListener;

const CANCEL: &str = "Please cancel my appointment immediately. This is urgent.";
const MOVE: &str = "Please reschedule my appointment for next month. There is no rush.";

fn questions() -> Result<Questions, ChannelError> {
    Ok(serde_json::from_value(json!({
        "cancel": {"instructions": "Does the caller want to cancel without rebooking?"},
        "intent": {
            "instructions": "Which action is requested?",
            "options": {"cancel": "Cancel entirely", "move": "Change the appointment date"}
        },
        "urgency": {
            "instructions": "How urgent is the request according to the caller?",
            "levels": ["No rush", "Normal", "Immediate attention"]
        }
    }))?)
}

async fn fixture(Json(request): Json<Value>) -> Result<Json<Value>, StatusCode> {
    if request.pointer("/questions/cancel/type") != Some(&json!("noul"))
        || request.pointer("/questions/intent/type") != Some(&json!("choice"))
        || request.pointer("/questions/urgency/type") != Some(&json!("score"))
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let (choice, p, score) = match request.get("state").and_then(Value::as_str) {
        Some(CANCEL) => ("cancel", 0.95, 1.9),
        Some(MOVE) => ("move", 0.05, 0.1),
        _ => return Err(StatusCode::BAD_REQUEST),
    };
    Ok(Json(json!({
        "model": "fixture", "usage": {},
        "answers": {
            "cancel": {"type": "noul", "noul": p},
            "intent": {"type": "choice", "choice": choice, "confidence": 0.95,
                       "probabilities": {"cancel": p, "move": 1.0 - p}},
            "urgency": {"type": "score", "score": score, "confidence": 0.95,
                        "probabilities": {"0": 1.0 - p, "1": 0.0, "2": p}}
        }
    })))
}

async fn offline() -> Result<Arc<dyn Classifier>, ChannelError> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}/v1", listener.local_addr()?);
    let app = Router::new().route("/v1/systemone", post(fixture));
    tokio::spawn(axum::serve(listener, app).into_future());
    // The external-server client goes directly to loopback and starts no model.
    Ok(Arc::new(LlamaCppClassifier::connect(&base, "fixture")?))
}

async fn check(provider: &dyn Classifier) -> Result<ExitCode, ChannelError> {
    let mut checks = Checks::default();
    let asked = questions()?;
    for (text, intent) in [(CANCEL, "cancel"), (MOVE, "move")] {
        // NVIDIA's hosted System One API requires a string for state.
        let state = SharedState::new(Value::String(text.into()));
        let start = Instant::now();
        let answers = provider.classify(&state, &asked).await?;
        let elapsed = start.elapsed();
        let probability = answers.yes("cancel")?;
        let action = answers.choice("intent")?;
        let score = answers.score("urgency")?;
        println!(
            "{text}\n{elapsed:.2?} | P(cancel) {probability:.3} | intent {action} | urgency {score:.3}/2"
        );
        let (cancel_ok, urgency_ok) = if intent == "cancel" {
            (
                probability > 0.5 && probability <= 1.0,
                score > 1.0 && score <= 2.0,
            )
        } else {
            (
                (0.0..0.5).contains(&probability),
                (0.0..1.0).contains(&score),
            )
        };
        checks.expect("cancellation probability", cancel_ok);
        checks.expect("requested action", action == intent);
        checks.expect("urgency on the 0 to 2 scale", urgency_ok);
    }
    Ok(checks.finish())
}

#[tokio::main]
async fn main() -> Result<ExitCode, ChannelError> {
    let args: Vec<_> = env::args().skip(1).collect();
    let provider = match args.as_slice() {
        [] => {
            println!("Offline | scripted System One server on loopback");
            offline().await?
        }
        [flag] if flag == "--live" => {
            println!("Live | two requests to the selected classifier");
            classifier::selected(false)
                .await?
                .ok_or("set CLASSIFIER for --live")?
        }
        _ => return Err("usage: decisions [--live]".into()),
    };
    let result = check(provider.as_ref()).await;
    let closed = provider.close().await;
    let code = result?;
    closed?;
    Ok(code)
}

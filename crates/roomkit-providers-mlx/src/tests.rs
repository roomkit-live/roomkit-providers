use super::{Classifier, MlxClassifier, MlxClassifierOptions, Questions, SharedState};
use serde_json::json;
use std::{path::PathBuf, process::Command, time::Duration};

const FIXTURE: &str = r#"
import json, struct, sys, time
def send(obj):
    data = json.dumps(obj).encode()
    sys.stdout.buffer.write(struct.pack('<I', len(data)) + data)
send({"ready": True})
for i, line in enumerate(sys.stdin.buffer):
    req = json.loads(line)
    assert req["questions"]["done"]["type"] == "noul"
    assert req["questions"]["route"]["criteria"]["a"] == "Annuler"
    assert req["questions"]["priority"]["criteria"] == ["Later", "Now"]
    action = req["state"]["action"]
    if action == "wait":
        time.sleep(60)
    if action == "reject":
        send({"error": "context"})
        continue
    if action == "oversized":
        sys.stdout.buffer.write(struct.pack('<I', 0xffffffff))
        continue
    if action == "crash":
        sys.exit("private details")
    send({"model": req["model"], "usage": {}, "answers": {
        "done": {"type": "noul", "noul": 0.25 if i == 0 else 0.75},
        "route": {"type": "choice", "choice": "a", "confidence": 1.0,
                  "probabilities": {"a": 1.0, "b": 0.0}},
        "priority": {"type": "score", "score": 1.0, "confidence": 1.0,
                     "probabilities": {"0": 0.0, "1": 1.0}}
    }})
"#;

fn fixture() -> MlxClassifier {
    let output = Command::new("python3")
        .args(["-I", "-c", "import sys; print(sys.executable)"])
        .output()
        .unwrap();
    let python = PathBuf::from(String::from_utf8(output.stdout).unwrap().trim());
    let mut classifier =
        MlxClassifier::new(".".into(), python, MlxClassifierOptions::default()).unwrap();
    classifier.script = FIXTURE;
    classifier
}

fn state(action: &str) -> SharedState {
    SharedState::new(json!({"action": action, "text": "à\n♡"}))
}

fn questions() -> Questions {
    serde_json::from_value(json!({
        "done": {"instructions": "Finished?"},
        "route": {"instructions": "Action?", "options": {"a": "Annuler", "b": "Reporter"}},
        "priority": {"instructions": "Urgent?", "levels": ["Later", "Now"]}
    }))
    .unwrap()
}

#[test]
fn invalid_paths_and_timeouts_are_rejected() {
    let exe = std::env::current_exe().unwrap();
    for timeout in [Duration::ZERO, Duration::MAX] {
        assert!(
            MlxClassifier::new(".".into(), exe.clone(), MlxClassifierOptions { timeout }).is_err()
        );
    }
    assert!(
        MlxClassifier::new(
            ".".into(),
            "python3".into(),
            MlxClassifierOptions::default()
        )
        .is_err()
    );
    assert!(MlxClassifier::new(exe.clone(), exe, MlxClassifierOptions::default()).is_err());
}

#[tokio::test]
async fn one_process_handles_batches_until_closed() {
    let classifier = fixture();
    let q = questions();
    let s = state("ok");
    assert!(
        classifier
            .classify(&s, &Questions::default())
            .await
            .is_err()
    );
    assert!(classifier.state.lock().await.worker.is_none());
    classifier.start().await.unwrap();
    let answers = classifier.classify(&s, &q).await.unwrap();
    assert!(answers.yes("done").unwrap() < 0.5);
    assert_eq!(answers.choice("route").unwrap(), "a");
    assert!(answers.score("priority").unwrap() > 0.9);
    classifier.start().await.unwrap();
    let error = classifier.classify(&state("reject"), &q).await.unwrap_err();
    assert!(error.to_string().contains("context"));
    assert!(
        classifier
            .classify(&s, &q)
            .await
            .unwrap()
            .yes("done")
            .unwrap()
            > 0.5
    );
    classifier.close().await.unwrap();
    classifier.close().await.unwrap();
    assert!(classifier.start().await.is_err());
    assert!(classifier.classify(&s, &q).await.is_err());
}

#[tokio::test]
async fn a_lost_or_cancelled_request_cannot_contaminate_the_next_batch() {
    let mut classifier = fixture();
    let q = questions();
    for action in ["oversized", "crash"] {
        let error = classifier.classify(&state(action), &q).await.unwrap_err();
        assert!(!error.to_string().contains("private"));
        assert!(classifier.state.lock().await.worker.is_none());
    }
    classifier.start().await.unwrap();
    classifier.timeout = Duration::from_millis(100);
    let error = classifier.classify(&state("wait"), &q).await.unwrap_err();
    assert!(error.to_string().contains("timed out"));
    assert!(classifier.state.lock().await.worker.is_none());
    classifier.timeout = Duration::from_secs(10);
    assert!(
        classifier
            .classify(&state("ok"), &q)
            .await
            .unwrap()
            .yes("done")
            .unwrap()
            < 0.5
    );
    classifier.close().await.unwrap();
}

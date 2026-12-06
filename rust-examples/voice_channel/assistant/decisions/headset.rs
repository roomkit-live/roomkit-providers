//! Speaking decisions for the single caller in the headset example.
use roomkit_ai::{
    ClassifierSpeakPolicyOptions,
    classifiers::{Question, Questions, ScoreQuestion, YesNoQuestion},
    speaking::ClassifierSpeakOverrides,
};
use serde_json::Value;
use std::sync::Arc;

pub(super) fn options() -> ClassifierSpeakPolicyOptions {
    ClassifierSpeakPolicyOptions {
        agent_role: "You are the voice assistant in a private conversation with the caller.".into(),
        // The decision model judges the current utterance. The chat model has the conversation history.
        history: 0,
        questions: Some(questions()),
        overrides: ClassifierSpeakOverrides {
            state: Some(Arc::new(|_, turn, standard| {
                let state = standard(turn)?;
                state.update(|value| {
                    // Quoting the old request for silence makes d1 judge it again on every new turn.
                    if let Some(listening) = value.pointer_mut("/agent/listening_only") {
                        *listening = Value::Bool(true);
                    }
                });
                Ok(state)
            })),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn questions() -> Questions {
    let directness = ScoreQuestion {
        instructions: "Who is the caller addressing? They are usually talking to the assistant. If they address someone else by name or are speaking to themselves, choose level zero.".into(),
        levels: [
            "Talking to oneself or explicitly speaking to a different person.",
            "Tentatively mentioning the assistant.",
            "Inviting the assistant to join indirectly.",
            "Speaking to the assistant in this call, with or without using its name.",
        ].map(str::to_owned).into(),
    };
    let questions = Questions::new();
    questions.insert("directness", Question::Score(directness));
    questions.insert("unfinished", yes_no(
        "Has the caller explicitly asked for more time to speak, or left a sentence hanging mid-phrase?",
        "The caller asks you to wait or breaks off mid-sentence.",
        "The caller has finished this greeting, statement or question.",
    ));
    questions.insert("request", yes_no(
        "Does the caller explicitly ask THIS assistant (rather than someone else) for help now?",
        "A question or request for the assistant.",
        "A remark, self-talk or something explicitly addressed to a different person.",
    ));
    questions.insert(
        "listen_request",
        yes_no(
            "Does the caller ask you to switch into listening-only mode for subsequent turns?",
            "An ongoing instruction to stay silent, only listen, or stop replying until invited.",
            "Ordinary conversation, or a request to skip only this reply.",
        ),
    );
    for (name, prompt) in [
        (
            "hush",
            "Did the caller explicitly tell the assistant to be silent or not answer? A question about getting an answer or hearing sound expects a reply.",
        ),
        (
            "asked_me",
            "Does the caller directly ask the assistant a question or ask it to respond now?",
        ),
        (
            "lift",
            "Does the caller explicitly give the assistant permission to resume normal conversation from now on?",
        ),
    ] {
        questions.insert(name, Question::YesNo(YesNoQuestion::new(prompt)));
    }
    questions
}

fn yes_no(instructions: &str, yes: &str, no: &str) -> Question {
    Question::YesNo(YesNoQuestion {
        instructions: instructions.into(),
        yes: Some(yes.into()),
        no: Some(no.into()),
    })
}

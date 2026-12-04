//! Reuse the complexity judgment from the speaking decision for this event.
use super::decisions::Decisions;
use roomkit::ChannelError;
use roomkit_ai::{
    AiRouter, AiRouterFuture, DynAiProvider, RouteReason, RouteRequest,
    classifiers::{ChoiceQuestion, Question, Questions},
};
use std::sync::Arc;

pub(super) fn questions() -> Result<Questions, ChannelError> {
    let options = [
        (
            "simple",
            "A greeting, a short factual answer, or recalling something already said.".into(),
        ),
        (
            "complex",
            "Reasoning through a problem, comparing trade-offs, or developing a plan.".into(),
        ),
    ]
    .into_iter()
    .collect();
    let q = ChoiceQuestion::new(
        "How much reasoning does the user's latest request need?",
        options,
    )?;
    Ok([("complexity", Question::Choice(q))].into_iter().collect())
}

pub(super) struct VoiceRouter {
    pub simple: Arc<dyn DynAiProvider>,
    pub complex: Arc<dyn DynAiProvider>,
    pub decisions: Decisions,
}

impl AiRouter for VoiceRouter {
    fn route(&self, request: RouteRequest) -> AiRouterFuture<'_> {
        // Let the selected model's normal retry policy handle failures.
        if request.reason == RouteReason::Retry {
            return Box::pin(std::future::ready(None));
        }
        let decision = request
            .event
            .as_ref()
            .and_then(|event| self.decisions.for_event(&event.id));
        // RoomKit records a choice under "<question>=<selected option>".
        let (label, model) = match decision.as_ref().map(|d| &d.judgments) {
            Some(j) if j.get("complexity=complex").is_some() => ("complex", &self.complex),
            Some(j) if j.get("complexity=simple").is_some() => ("simple", &self.simple),
            _ => ("default (no judgment)", &self.simple),
        };
        println!("Route | {label} | {}", model.dyn_model_name());
        Box::pin(std::future::ready(Some(Arc::clone(model))))
    }
}

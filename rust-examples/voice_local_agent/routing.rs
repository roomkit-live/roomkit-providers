//! Reuse the complexity judgment from the speaking decision for this event.
use super::{decisions::Decisions, models::Models};
use roomkit::ChannelError;
use roomkit_ai::{
    AiRouter, AiRouterFuture, RouteReason, RouteRequest,
    classifiers::{ChoiceQuestion, Question, Questions},
};
use std::sync::Arc;

pub(super) fn questions(instructions: String) -> Result<Questions, ChannelError> {
    let options = [
        (
            "simple",
            "Use the model configured for the simple route.".into(),
        ),
        (
            "complex",
            "Use the model configured for the complex route.".into(),
        ),
    ]
    .into_iter()
    .collect();
    let q = ChoiceQuestion::new(instructions, options)?;
    Ok([("complexity", Question::Choice(q))].into_iter().collect())
}

pub(super) struct VoiceRouter {
    pub models: Models,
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
            Some(j) if j.get("complexity=complex").is_some() => ("complex", &self.models.complex),
            Some(j) if j.get("complexity=simple").is_some() => ("simple", &self.models.simple),
            _ => ("default (no judgment)", &self.models.simple),
        };
        println!(
            "Route | {label} | {} {}",
            model.dyn_name(),
            model.dyn_model_name()
        );
        Box::pin(std::future::ready(Some(Arc::clone(model))))
    }
}

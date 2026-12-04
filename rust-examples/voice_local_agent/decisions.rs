//! Observe the policy decision for the current voice turn.
use roomkit::{
    ChannelError, HookOptions, HookTrigger, RoomKit,
    model::{ChannelId, EventId, HookResult, RoomContext, hook::AllowOptions},
};
use roomkit_ai::{SpeakDecision, SpeakDecisionEvent, speaking::SpeakMode};
use tokio::sync::watch;

#[derive(Clone)]
pub(super) struct Decisions(watch::Receiver<Option<(EventId, SpeakDecision)>>);

impl Decisions {
    pub(super) fn observe(kit: &RoomKit, assistant: &ChannelId) -> Result<Self, ChannelError> {
        let (tx, rx) = watch::channel(None);
        let assistant = assistant.clone();
        // The voice loop awaits one delivery at a time. Record its decision
        // synchronously so completion can distinguish silence from a missing reply.
        kit.hook(
            HookTrigger::OnSpeakDecision,
            move |report: SpeakDecisionEvent, _: RoomContext| {
                if report.channel_id == assistant.as_str() && !report.late {
                    let mode = report.decision.mode;
                    println!(
                        "Decision | {mode:?} | {} | {:.0} ms",
                        report.decision.reason, report.duration_ms
                    );
                    tx.send_replace(Some((report.event.snapshot().id, report.decision)));
                }
                std::future::ready(HookResult::allow(AllowOptions::default()))
            },
            HookOptions::default(),
        )?;
        Ok(Self(rx))
    }

    pub(super) fn for_event(&self, event: &EventId) -> Option<SpeakDecision> {
        self.0
            .borrow()
            .as_ref()
            .filter(|(id, _)| id == event)
            .map(|(_, decision)| decision.clone())
    }

    pub(super) fn is_silent(&self, event: &EventId) -> bool {
        self.for_event(event)
            .is_some_and(|d| d.mode == SpeakMode::Silent)
    }
}

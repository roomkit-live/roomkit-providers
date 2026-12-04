//! Observe the policy decision for the current voice turn.
use roomkit::{
    ChannelError, HookOptions, HookTrigger, RoomKit,
    model::{ChannelId, EventId, HookResult, RoomContext, hook::AllowOptions},
};
use roomkit_ai::{
    ClassifierSpeakPolicy, ClassifierSpeakPolicyOptions, SpeakDecisionEvent, SpeakPolicy,
    speaking::SpeakMode,
};
use roomkit_providers_jev::{JevClassifier, JevClassifierOptions};
use std::{env, sync::Arc};
use tokio::sync::watch;

pub(super) fn from_env() -> Result<Option<Arc<dyn SpeakPolicy>>, ChannelError> {
    match env::var("CLASSIFIER") {
        Err(env::VarError::NotPresent) => Ok(None),
        Ok(name) if name == "jev" => {
            let classifier = JevClassifier::new(None, JevClassifierOptions::default())?;
            let policy = ClassifierSpeakPolicy::new(
                Arc::new(classifier),
                "Claude",
                ClassifierSpeakPolicyOptions::default(),
            )?;
            println!("Speaking policy | Jev | listening for Claude");
            Ok(Some(Arc::new(policy)))
        }
        _ => Err("set CLASSIFIER=jev to enable the speaking policy, or leave it unset".into()),
    }
}

pub(super) struct Decisions(watch::Receiver<Option<EventId>>);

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
                    tx.send_replace(
                        (mode == SpeakMode::Silent).then(|| report.event.snapshot().id),
                    );
                }
                std::future::ready(HookResult::allow(AllowOptions::default()))
            },
            HookOptions::default(),
        )?;
        Ok(Self(rx))
    }

    pub(super) fn is_silent(&self, event: &EventId) -> bool {
        self.0.borrow().as_ref() == Some(event)
    }
}

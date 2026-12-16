//! Optional classifier for the voice channel's speaking policy.
mod headset;
use roomkit::{
    ChannelError, HookOptions, HookTrigger, RoomKit,
    model::{HookResult, RoomContext, hook::AllowOptions},
};
use roomkit_ai::{ClassifierSpeakPolicy, SpeakPolicy};
use std::{env, sync::Arc};

pub(super) async fn selected(kit: &RoomKit) -> Result<Option<Arc<dyn SpeakPolicy>>, ChannelError> {
    let Some(classifier) = crate::classifier::selected(false).await? else {
        return Ok(None);
    };
    let name = env::var("VOICE_ASSISTANT_NAME").unwrap_or_else(|_| "Claude".into());
    println!("Headset conversation with {name}");
    observe(kit)?;
    Ok(Some(Arc::new(ClassifierSpeakPolicy::new(
        classifier,
        &name,
        headset::options(),
    )?)))
}

fn observe(kit: &RoomKit) -> Result<(), ChannelError> {
    kit.hook(
        HookTrigger::OnSpeakDecision,
        |report: roomkit_ai::SpeakDecisionEvent, _: RoomContext| {
            if !report.late {
                println!(
                    "Decision | {:?} | {} | {:.0} ms",
                    report.decision.mode, report.decision.reason, report.duration_ms
                );
            }
            std::future::ready(HookResult::allow(AllowOptions::default()))
        },
        HookOptions::default(),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests;

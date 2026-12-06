//! Optional local System One model for the voice channel's speaking policy.
use roomkit::{
    ChannelError, HookOptions, HookTrigger, RoomKit,
    model::{HookResult, RoomContext, hook::AllowOptions},
};
use roomkit_ai::{ClassifierSpeakPolicy, ClassifierSpeakPolicyOptions, SpeakPolicy};
use roomkit_providers_llamacpp::{LlamaCppClassifier, LlamaCppConfig};
use std::{env, sync::Arc};

pub(super) async fn selected(kit: &RoomKit) -> Result<Option<Arc<dyn SpeakPolicy>>, ChannelError> {
    match env::var("CLASSIFIER").as_deref() {
        Err(env::VarError::NotPresent) | Ok("off") => return Ok(None),
        Ok("llamacpp") => {}
        _ => return Err("CLASSIFIER must be off or llamacpp".into()),
    }
    let (classifier, model) = match env::var("CLASSIFIER_BASE_URL") {
        Ok(base) => {
            let alias = env::var("CLASSIFIER_MODEL").map_err(
                |_| "set CLASSIFIER_MODEL to the decision alias served at CLASSIFIER_BASE_URL",
            )?;
            (LlamaCppClassifier::connect(&base, &alias)?, alias)
        }
        Err(env::VarError::NotPresent) => {
            let model =
                env::var("CLASSIFIER_MODEL").unwrap_or_else(|_| "LiquidAI/d1-2B-GGUF:Q8_0".into());
            let mut config = LlamaCppConfig::new(&model);
            config.binary = env::var_os("CLASSIFIER_SERVER_BINARY").map(Into::into);
            (LlamaCppClassifier::new(config)?, model)
        }
        Err(e) => return Err(e.into()),
    };
    classifier.start().await?;
    let name = env::var("VOICE_ASSISTANT_NAME").unwrap_or_else(|_| "Claude".into());
    println!("Speaking policy | llama.cpp System One | {model} | listening for {name}");
    observe(kit)?;
    Ok(Some(Arc::new(ClassifierSpeakPolicy::new(
        Arc::new(classifier),
        &name,
        ClassifierSpeakPolicyOptions::default(),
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

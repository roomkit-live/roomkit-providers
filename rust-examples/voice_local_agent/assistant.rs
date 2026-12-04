//! Configure the room's assistant with a fixed model or a per-turn router.
use super::{
    DEFAULT_MODEL, REASONING_EFFORT,
    decisions::Decisions,
    models::{DEFAULT_INSTRUCTIONS, Models, RoutingConfig},
    routing::{self, VoiceRouter},
};
use roomkit::{ChannelError, RoomKit, model::ChannelId};
use roomkit_ai::{
    AiChannel, AiChannelOptions, AiProvider, Classifier, ClassifierSpeakPolicy,
    ClassifierSpeakPolicyOptions, SpeakPolicy, classifiers::Questions,
};
use roomkit_providers_anthropic::{Anthropic, AnthropicConfig};
use roomkit_providers_jev::{JevClassifier, JevClassifierOptions};
use std::{env, path::Path, sync::Arc};

pub(super) enum Assistant<P> {
    Fixed(P, Option<Arc<dyn SpeakPolicy>>),
    Routed {
        models: Models,
        instructions: String,
        classifier: Arc<dyn Classifier>,
    },
}

impl Assistant<Anthropic> {
    pub(super) fn from_env() -> Result<Self, ChannelError> {
        let classifier = setting("CLASSIFIER")?;
        if classifier.as_deref().is_some_and(|name| name != "jev") {
            return Err(
                "set CLASSIFIER=jev to enable the speaking policy, or leave it unset".into(),
            );
        }
        if let Some(path) = setting("MODEL_ROUTING_CONFIG")? {
            let (models, instructions) = RoutingConfig::read(Path::new(&path))?;
            return Self::routed(models, instructions);
        }
        let key = env::var("ANTHROPIC_API_KEY")?;
        let make_model = |name: String| Anthropic::new(AnthropicConfig::new(key.clone(), name));
        let simple =
            make_model(env::var("ANTHROPIC_MODEL").unwrap_or_else(|_| DEFAULT_MODEL.into()))?;
        if let Some(name) = setting("ANTHROPIC_COMPLEX_MODEL")? {
            let models = Models {
                reasoning_effort: Some(REASONING_EFFORT.into()),
                simple: Arc::new(simple),
                complex: Arc::new(make_model(name)?),
            };
            return Self::routed(models, DEFAULT_INSTRUCTIONS.into());
        }
        println!(
            "LLM: {} (requested reasoning effort: {REASONING_EFFORT})",
            simple.model_name()
        );
        let policy = classifier.map(|_| policy(jev()?, None)).transpose()?;
        Ok(Self::Fixed(simple, policy))
    }

    fn routed(models: Models, instructions: String) -> Result<Self, ChannelError> {
        println!(
            "Routing | simple: {} {} | complex: {} {} | reasoning effort: {}",
            models.simple.dyn_name(),
            models.simple.dyn_model_name(),
            models.complex.dyn_name(),
            models.complex.dyn_model_name(),
            models
                .reasoning_effort
                .as_deref()
                .unwrap_or("model default"),
        );
        Ok(Self::Routed {
            models,
            instructions,
            classifier: jev()?,
        })
    }
}

fn jev() -> Result<Arc<dyn Classifier>, ChannelError> {
    let classifier = JevClassifier::new(None, JevClassifierOptions::default())?;
    println!("Speaking policy | Jev | listening for Claude");
    Ok(Arc::new(classifier))
}

fn setting(name: &str) -> Result<Option<String>, ChannelError> {
    match env::var(name) {
        Ok(value) if value.trim().is_empty() => Err(format!("{name} must not be empty").into()),
        Ok(value) => Ok(Some(value)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn policy(
    classifier: Arc<dyn Classifier>,
    questions: Option<Questions>,
) -> Result<Arc<dyn SpeakPolicy>, ChannelError> {
    Ok(Arc::new(ClassifierSpeakPolicy::new(
        classifier,
        "Claude",
        ClassifierSpeakPolicyOptions {
            questions,
            ..Default::default()
        },
    )?))
}

fn options(speak_policy: Option<Arc<dyn SpeakPolicy>>, effort: Option<&str>) -> AiChannelOptions {
    AiChannelOptions {
        speak_policy,
        reasoning_effort: effort.map(str::to_owned),
        system_prompt: Some("You are a voice assistant. Reply in the user's language, in one or two short sentences suitable for speaking aloud.".into()),
        ..Default::default()
    }
}

impl<P: AiProvider + 'static> Assistant<P> {
    pub(super) fn register(
        self,
        kit: &RoomKit,
        id: &ChannelId,
    ) -> Result<(Option<Decisions>, Option<Models>), ChannelError> {
        match self {
            Self::Fixed(model, policy) => {
                let decisions = policy
                    .as_ref()
                    .map(|_| Decisions::observe(kit, id))
                    .transpose()?;
                kit.register_channel(AiChannel::new(
                    id.clone(),
                    model,
                    options(policy, Some(REASONING_EFFORT)),
                )?)?;
                Ok((decisions, None))
            }
            Self::Routed {
                models,
                instructions,
                classifier,
            } => {
                let policy = policy(classifier, Some(routing::questions(instructions)?))?;
                let decisions = Decisions::observe(kit, id)?;
                let router = VoiceRouter {
                    models: models.clone(),
                    decisions: decisions.clone(),
                };
                kit.register_channel(AiChannel::routed(
                    id.clone(),
                    router,
                    options(Some(policy), models.reasoning_effort.as_deref()),
                )?)?;
                Ok((Some(decisions), Some(models)))
            }
        }
    }
}

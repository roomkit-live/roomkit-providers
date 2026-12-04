//! Configure the room's assistant with a fixed model or a per-turn router.
use super::{
    DEFAULT_MODEL, REASONING_EFFORT,
    decisions::Decisions,
    routing::{self, VoiceRouter},
};
use roomkit::{ChannelError, RoomKit, model::ChannelId};
use roomkit_ai::{
    AiChannel, AiChannelOptions, AiProvider, Classifier, ClassifierSpeakPolicy,
    ClassifierSpeakPolicyOptions, SpeakPolicy, classifiers::Questions,
};
use roomkit_providers_anthropic::{Anthropic, AnthropicConfig};
use roomkit_providers_jev::{JevClassifier, JevClassifierOptions};
use std::{env, sync::Arc};

pub(super) enum Assistant<P> {
    Fixed(P, Option<Arc<dyn SpeakPolicy>>),
    Routed {
        simple: P,
        complex: P,
        classifier: Arc<dyn Classifier>,
    },
}

impl Assistant<Anthropic> {
    pub(super) fn from_env() -> Result<Self, ChannelError> {
        let key = env::var("ANTHROPIC_API_KEY")?;
        let make_model = |name: String| Anthropic::new(AnthropicConfig::new(key.clone(), name));
        let simple =
            make_model(env::var("ANTHROPIC_MODEL").unwrap_or_else(|_| DEFAULT_MODEL.into()))?;
        let complex = setting("ANTHROPIC_COMPLEX_MODEL")?;
        let classifier = setting("CLASSIFIER")?;
        if classifier.as_deref().is_some_and(|name| name != "jev") {
            return Err(
                "set CLASSIFIER=jev to enable the speaking policy, or leave it unset".into(),
            );
        }
        println!(
            "LLM: {} (requested reasoning effort: {REASONING_EFFORT})",
            simple.model_name()
        );
        if complex.is_none() && classifier.is_none() {
            return Ok(Self::Fixed(simple, None));
        }
        let jev = Arc::new(JevClassifier::new(None, JevClassifierOptions::default())?);
        println!("Speaking policy | Jev | listening for Claude");
        if let Some(name) = complex {
            let complex = make_model(name)?;
            println!(
                "Routing | simple: {} | complex: {}",
                simple.model_name(),
                complex.model_name()
            );
            Ok(Self::Routed {
                simple,
                complex,
                classifier: jev,
            })
        } else {
            Ok(Self::Fixed(simple, Some(policy(jev, None)?)))
        }
    }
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

fn options(speak_policy: Option<Arc<dyn SpeakPolicy>>) -> AiChannelOptions {
    AiChannelOptions {
        speak_policy,
        reasoning_effort: Some(REASONING_EFFORT.into()),
        system_prompt: Some("You are a voice assistant. Reply in the user's language, in one or two short sentences suitable for speaking aloud.".into()),
        ..Default::default()
    }
}

impl<P: AiProvider + 'static> Assistant<P> {
    pub(super) fn register(
        self,
        kit: &RoomKit,
        id: &ChannelId,
    ) -> Result<Option<Decisions>, ChannelError> {
        match self {
            Self::Fixed(model, policy) => {
                let decisions = policy
                    .as_ref()
                    .map(|_| Decisions::observe(kit, id))
                    .transpose()?;
                kit.register_channel(AiChannel::new(id.clone(), model, options(policy))?)?;
                Ok(decisions)
            }
            Self::Routed {
                simple,
                complex,
                classifier,
            } => {
                let policy = policy(classifier, Some(routing::questions()?))?;
                let decisions = Decisions::observe(kit, id)?;
                let router = VoiceRouter {
                    simple: Arc::new(simple),
                    complex: Arc::new(complex),
                    decisions: decisions.clone(),
                };
                kit.register_channel(AiChannel::routed(
                    id.clone(),
                    router,
                    options(Some(policy)),
                )?)?;
                Ok(Some(decisions))
            }
        }
    }
}

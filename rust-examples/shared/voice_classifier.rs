//! Decision providers shared by the classifier and voice examples.
use roomkit::ChannelError;
use roomkit_ai::Classifier;
use roomkit_providers_gemini::{GeminiClassifier, GeminiClassifierOptions};
use roomkit_providers_jev::{JevClassifier, JevClassifierOptions};
use roomkit_providers_llamacpp::{LlamaCppClassifier, LlamaCppConfig};
use roomkit_providers_mlx::{MlxClassifier, MlxClassifierOptions};
use roomkit_providers_openai::{OpenAiClassifier, OpenAiClassifierOptions};
use roomkit_providers_system_one::{SystemOneClassifier, SystemOneClassifierOptions};
use std::{env, sync::Arc};

fn setting(name: &str) -> Result<Option<String>, ChannelError> {
    match env::var(name) {
        Ok(s) if s.trim().is_empty() => Err(format!("{name} must not be empty").into()),
        Ok(s) => Ok(Some(s)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn required(name: &str) -> Result<String, ChannelError> {
    setting(name)?.ok_or_else(|| format!("set {name} for the selected classifier").into())
}

pub(crate) async fn selected(routing: bool) -> Result<Option<Arc<dyn Classifier>>, ChannelError> {
    let selected = setting("CLASSIFIER")?;
    let name = selected
        .as_deref()
        .unwrap_or(if routing { "jev" } else { "off" });
    if name == "off" {
        return if routing {
            Err("model routing needs a classifier".into())
        } else {
            Ok(None)
        };
    }
    let model = setting("CLASSIFIER_MODEL")?;
    let classifier: Arc<dyn Classifier> = match name {
        "jev" => Arc::new(JevClassifier::new(
            None,
            JevClassifierOptions {
                model,
                ..Default::default()
            },
        )?),
        "gemini" => {
            let mut options = GeminiClassifierOptions::default();
            if let Some(model) = model {
                options.model = model;
            }
            Arc::new(GeminiClassifier::new(
                Some(&required("GEMINI_API_KEY")?),
                options,
            )?)
        }
        "openai" => {
            let mut options = OpenAiClassifierOptions::default();
            if let Some(model) = model {
                options.model = model;
            }
            Arc::new(OpenAiClassifier::new(
                Some(&required("OPENAI_API_KEY")?),
                options,
            )?)
        }
        "system_one" | "nemotron" => Arc::new(SystemOneClassifier::new(
            &required("CLASSIFIER_BASE_URL")?,
            model
                .as_deref()
                .or_else(|| {
                    (name == "nemotron").then_some("nvidia/NVIDIA-Nemotron-3.5-Decision-8B-BF16")
                })
                .ok_or("set CLASSIFIER_MODEL for the System One server")?,
            SystemOneClassifierOptions {
                api_key: setting("CLASSIFIER_API_KEY")?,
                ..Default::default()
            },
        )?),
        "mlx" => {
            let classifier = MlxClassifier::new(
                required("CLASSIFIER_MODEL")?.into(),
                required("CLASSIFIER_PYTHON")?.into(),
                MlxClassifierOptions::default(),
            )?;
            classifier.start().await?;
            Arc::new(classifier)
        }
        "llamacpp" => {
            let classifier = if let Some(base) = setting("CLASSIFIER_BASE_URL")? {
                let alias = model.ok_or(
                    "set CLASSIFIER_MODEL to the decision alias served at CLASSIFIER_BASE_URL",
                )?;
                LlamaCppClassifier::connect(&base, &alias)?
            } else {
                let mut config =
                    LlamaCppConfig::new(model.unwrap_or_else(|| "LiquidAI/d1-2B-GGUF:Q8_0".into()));
                config.binary = env::var_os("CLASSIFIER_SERVER_BINARY").map(Into::into);
                LlamaCppClassifier::new(config)?
            };
            classifier.start().await?;
            Arc::new(classifier)
        }
        _ => {
            return Err(
                "CLASSIFIER must be off, jev, gemini, openai, llamacpp, mlx, nemotron or system_one"
                    .into(),
            );
        }
    };
    println!("Classifier | {name}");
    Ok(Some(classifier))
}

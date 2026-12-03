//! Lazy model acquisition and independent sessions over the loaded weights.

mod library;
mod sampling;
mod tools;
mod turn;

use roomkit_ai::{AiContext, ModelInfo, ProviderError, ProviderStream};
use roomkit_providers_client::items::items;
use tokio::sync::{OnceCell, RwLock};
use tokio_util::sync::CancellationToken;
use uzu::{
    engine::{Engine, EngineConfig},
    session::chat::{ChatInstance, ChatSession},
    storage::{DownloadManagerType, DownloadPhase},
    types::{
        basic::ReasoningEffort,
        model::Model,
        session::chat::{ChatConfig, ChatMessage, ChatModelCapabilities},
    },
};

use super::{PLATFORM, UzuConfig, error};

#[derive(Default)]
struct Resources {
    engine: OnceCell<Engine>,
    model: OnceCell<LocalModel>,
    instance: OnceCell<ChatInstance>,
}

struct LocalModel {
    model: Model,
    capabilities: ChatModelCapabilities,
}

impl Resources {
    async fn engine(&self, config: &UzuConfig) -> Result<&Engine, ProviderError> {
        self.engine
            .get_or_try_init(|| async {
                // Catalogue lookups and inference can own separate engines in the same app.
                // NSURLSession routes background completions by a single bundle-wide ID.
                let mut settings = EngineConfig::default()
                    .with_measure_energy(false)
                    .with_download_manager_type(DownloadManagerType::Universal);
                if let Some(path) = &config.cache_dir {
                    settings.base_path = Some(path.clone());
                }
                Engine::new(settings).await.map_err(error)
            })
            .await
    }

    async fn session(
        &self,
        config: &UzuConfig,
        context: &AiContext,
        messages: &mut Vec<ChatMessage>,
    ) -> Result<(ChatSession, bool), ProviderError> {
        let engine = self.engine(config).await?;
        let model = self
            .model
            .get_or_try_init(|| describe(engine, &config.model))
            .await?;
        let caps = &model.capabilities;
        if !context.tools.is_empty() && !caps.supports_tools {
            return Err(error(format!("{} does not support tools", config.model)));
        }
        if context.tools.is_empty() && caps.requires_tools {
            return Err(error(format!(
                "{} requires tool declarations",
                config.model
            )));
        }
        turn::set_reasoning(messages, context, caps)?;
        let instance = self
            .instance
            .get_or_try_init(|| load(engine, &model.model, config.download_missing))
            .await?;
        // Each RoomKit request carries its own transcript and gets an independent KV cache.
        let session = engine.chat_with_instance(instance).await.map_err(error)?;
        Ok((session, caps.supports_multiple_tool_calls))
    }
}

async fn describe(engine: &Engine, id: &str) -> Result<LocalModel, ProviderError> {
    let model = engine
        .model(id.to_owned())
        .await
        .map_err(error)?
        .filter(local_chat)
        .ok_or_else(|| {
            error(format!(
                "No on-device Uzu chat model named '{id}'. Choose a model from list_models()."
            ))
        })?;
    let capabilities = engine
        .chat_model_info(&model)
        .await
        .map_err(error)?
        .ok_or_else(|| error("Uzu model has no chat capabilities"))?
        .capabilities;
    Ok(LocalModel {
        model,
        capabilities,
    })
}

async fn load(
    engine: &Engine,
    model: &Model,
    download_missing: bool,
) -> Result<ChatInstance, ProviderError> {
    if engine.model_path(model).await.is_none() {
        if !download_missing {
            // A separate library engine may have installed the model since the previous turn.
            let state = engine.refresh_download_state(model).await.map_err(error)?;
            if !matches!(state.phase, DownloadPhase::Downloaded {}) {
                return Err(error(format!(
                    "Mirai model {} is not installed. Install it in the model library before sending a message.",
                    model.name()
                )));
            }
        } else {
            tracing::info!(model = %model.identifier, "Downloading Uzu model");
            let mut next = 10;
            library::download(engine, model, &CancellationToken::new(), |done, total| {
                let percent = done.saturating_mul(100).checked_div(total).unwrap_or(0);
                if percent >= next {
                    tracing::info!(model = %model.identifier, percent, "Downloading Uzu model");
                    next = percent + 10;
                }
            })
            .await?;
        }
    }
    engine
        .chat_instance(model.clone(), ChatConfig::default())
        .await
        .map_err(error)
}

fn local_chat(model: &Model) -> bool {
    model.is_on_device()
        && model.is_chat_capable()
        && model
            .backends
            .first()
            .is_some_and(|b| b.identifier == "uzu")
}

async fn catalogue(engine: &Engine) -> Result<Vec<ModelInfo>, ProviderError> {
    let models = engine.refresh_models().await.map_err(error)?;
    let mut catalogue = Vec::new();
    for model in models.into_iter().filter(local_chat) {
        let id = model
            .repo_ids()
            .into_iter()
            .next()
            .unwrap_or_else(|| model.identifier.clone());
        let mut entry = ModelInfo::new(id);
        entry.display_name = Some(model.name());
        entry.supports_vision = Some(false);
        match engine.chat_model_info(&model).await {
            Ok(Some(info)) => {
                entry.context_window = info.context_length.map(u64::from);
                let caps = info.capabilities;
                for (enabled, tag) in [
                    (caps.supports_tools, "tools"),
                    (caps.supports_multiple_tool_calls, "multiple_tool_calls"),
                    (caps.supports_reasoning, "reasoning"),
                    (caps.supports_disable_reasoning, "reasoning_toggle"),
                ] {
                    if enabled {
                        entry.capabilities.push(tag.into());
                    }
                }
                entry.capabilities.extend(
                    caps.reasoning_efforts
                        .iter()
                        .filter(|level| {
                            matches!(
                                level,
                                ReasoningEffort::Low
                                    | ReasoningEffort::Medium
                                    | ReasoningEffort::High
                                    | ReasoningEffort::XHigh
                            )
                        })
                        .map(|level| format!("reasoning_effort_{level}")),
                );
            }
            Ok(None) => (),
            Err(e) => {
                tracing::warn!(model = %entry.id, "Could not read Uzu model capabilities: {e}");
            }
        }
        catalogue.push(entry);
    }
    Ok(catalogue)
}

pub(super) struct Runtime {
    resources: RwLock<Resources>,
    closed: CancellationToken,
}

impl Runtime {
    pub(super) fn new() -> Result<Self, ProviderError> {
        if !objc2::available!(macos = 26.4) {
            return Err(error(PLATFORM));
        }
        Ok(Self {
            resources: RwLock::default(),
            closed: CancellationToken::new(),
        })
    }

    pub(super) async fn models(&self, config: &UzuConfig) -> Result<Vec<ModelInfo>, ProviderError> {
        tokio::select! {
            biased;
            () = self.closed.cancelled() => Err(error("Uzu provider is closed")),
            result = async {
                let engine = self.resources.read().await.engine(config).await?.clone();
                catalogue(&engine).await
            } => result,
        }
    }

    pub(super) fn events<'a>(
        &'a self,
        config: &'a UzuConfig,
        context: &'a AiContext,
    ) -> ProviderStream<'a> {
        Box::pin(items(move |out| async move {
            let result = tokio::select! {
                biased;
                () = self.closed.cancelled() => Err(error("Uzu provider is closed")),
                result = async {
                    let (mut messages, settings) = turn::request(context, config)?;
                    let (session, multiple) = self.resources.read().await.session(config, context, &mut messages).await?;
                    let tools = tools::Tools::declare(&context.tools, &mut messages);
                    let replies = session.reply_with_stream(messages, settings).await;
                    let _cancel = replies.cancel_token().into_inner().drop_guard();
                    turn::read(&replies, &config.model, &tools, multiple, &out).await
                } => result,
            };
            if let Err(failure) = result {
                out.give(Err(failure)).await;
            }
        }))
    }

    pub(super) async fn close(&self) {
        self.closed.cancel();
        *self.resources.write().await = Resources::default();
    }
}

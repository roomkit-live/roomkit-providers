//! Lazy model acquisition and independent sessions over the loaded weights.

mod turn;

use roomkit_ai::{AiContext, ModelInfo, ProviderError, ProviderStream};
use roomkit_providers_client::items::items;
use tokio::sync::{OnceCell, RwLock};
use tokio_util::sync::CancellationToken;
use uzu::{
    engine::{Engine, EngineConfig},
    session::chat::{ChatInstance, ChatSession},
    storage::DownloadPhase,
    types::{
        model::Model,
        session::chat::{ChatConfig, ChatModelCapabilities},
    },
};

use super::{PLATFORM, UzuConfig, error};

#[derive(Default)]
struct Resources {
    engine: OnceCell<Engine>,
    model: OnceCell<LoadedModel>,
}

struct LoadedModel {
    instance: ChatInstance,
    capabilities: ChatModelCapabilities,
}

impl Resources {
    async fn engine(&self, config: &UzuConfig) -> Result<&Engine, ProviderError> {
        self.engine
            .get_or_try_init(|| async {
                let mut settings = EngineConfig::default().with_measure_energy(false);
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
    ) -> Result<(ChatSession, ChatModelCapabilities), ProviderError> {
        let engine = self.engine(config).await?;
        let model = self
            .model
            .get_or_try_init(|| load(engine, &config.model))
            .await?;
        // Each RoomKit request carries its own transcript. Share the weights,
        // and create a new session with independent history and KV cache.
        let session = engine
            .chat_with_instance(&model.instance)
            .await
            .map_err(error)?;
        Ok((session, model.capabilities.clone()))
    }
}

async fn load(engine: &Engine, id: &str) -> Result<LoadedModel, ProviderError> {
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
    if engine.model_path(&model).await.is_none() {
        tracing::info!(model = id, "Downloading Uzu model");
        let download = engine.download(&model).await.map_err(error)?;
        let mut next = 10;
        while let Some(state) = download.next().await {
            let percent = state
                .downloaded_bytes
                .saturating_mul(100)
                .checked_div(state.total_bytes)
                .unwrap_or(0);
            if percent >= next {
                tracing::info!(model = id, percent, "Downloading Uzu model");
                next = percent + 10;
            }
        }
        let state = engine.ready_download_state(&model).await.map_err(error)?;
        if let DownloadPhase::Error { message } = state.phase {
            return Err(error(format!("Uzu model download failed: {message}")));
        }
        if !matches!(state.phase, DownloadPhase::Downloaded {}) {
            return Err(error(format!(
                "Uzu model download stopped: {}",
                state.name()
            )));
        }
    }
    let capabilities = engine
        .chat_model_info(&model)
        .await
        .map_err(error)?
        .ok_or_else(|| error("Uzu model has no chat capabilities"))?
        .capabilities;
    let instance = engine
        .chat_instance(model, ChatConfig::default())
        .await
        .map_err(error)?;
    Ok(LoadedModel {
        instance,
        capabilities,
    })
}

fn local_chat(model: &Model) -> bool {
    model.is_on_device()
        && model.is_chat_capable()
        && model
            .backends
            .first()
            .is_some_and(|b| b.identifier == "uzu")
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
                let models = engine.refresh_models().await.map_err(error)?;
                Ok(models.into_iter().filter(local_chat).map(|model| {
                    let mut entry = ModelInfo::new(model.repo_ids().into_iter().next().unwrap_or_else(|| model.identifier.clone()));
                    entry.display_name = Some(model.name());
                    entry
                }).collect())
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
                    let (session, capabilities) = self.resources.read().await.session(config).await?;
                    turn::set_reasoning(&mut messages, context, &capabilities)?;
                    let replies = session.reply_with_stream(messages, settings).await;
                    let _cancel = replies.cancel_token().into_inner().drop_guard();
                    turn::read(&replies, &config.model, &out).await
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

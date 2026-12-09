//! Lazy model acquisition and independent sessions over the loaded weights.

mod capabilities;
mod checkpoint;
mod context;
mod history;
mod library;
mod sampling;
mod tools;
mod turn;

use roomkit_ai::{AiContext, FinishReason, ModelInfo, ProviderError, ProviderStream, StreamEvent};
use roomkit_providers_client::items::items;
use serde::Deserialize;
use tokio::sync::{Mutex, OnceCell, RwLock};
use tokio_util::sync::CancellationToken;
use uzu::{
    engine::{Engine, EngineConfig},
    session::chat::{ChatInstance, ChatSession},
    storage::{DownloadManagerType, DownloadPhase},
    types::{
        basic::ReasoningEffort,
        model::{Model, ModelSpecialization},
        session::chat::{ChatContentBlock, ChatMessage, ChatModelCapabilities},
    },
};

use super::{UzuConfig, error};

#[derive(Default)]
struct Resources {
    engine: OnceCell<Engine>,
    model: OnceCell<LocalModel>,
    instance: OnceCell<context::Loaded>,
    // Keep at most one idle KV cache per loaded model. In-flight requests own their session.
    idle: Mutex<Option<(String, CachedChat)>>,
}

struct CachedChat {
    session: ChatSession,
    // Positions of replies whose tool calls we returned with schema-typed arguments.
    replay: capabilities::Replay,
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

    async fn instance(
        &self,
        config: &UzuConfig,
        context: &AiContext,
        messages: &mut Vec<ChatMessage>,
    ) -> Result<(&Engine, &ChatInstance, bool, bool), ProviderError> {
        let engine = self.engine(config).await?;
        let model = self
            .model
            .get_or_try_init(|| describe(engine, &config.model))
            .await?;
        if !model.model.is_vision_capable()
            && messages
                .iter()
                .flat_map(|m| &m.content)
                .any(|b| matches!(b, ChatContentBlock::Image { .. }))
        {
            return Err(error(format!(
                "{} does not support image input",
                config.model
            )));
        }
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
            .get_or_try_init(|| load(engine, &model.model, config))
            .await?;
        Ok((
            engine,
            &instance.instance,
            caps.supports_multiple_tool_calls,
            model
                .model
                .encoding
                .as_ref()
                .and_then(|v| serde_json::from_str::<serde_json::Value>(&v.json).ok())
                .is_some_and(|v| {
                    v.get("type").and_then(|x| x.as_str()) == Some("hanashi")
                        && v.get("name").and_then(|x| x.as_str()) == Some("qwen4")
                }),
        ))
    }

    async fn resume(
        &self,
        room: Option<&str>,
        messages: &mut Vec<ChatMessage>,
        tools: &tools::Tools,
        current: Option<&capabilities::Capabilities>,
    ) -> Result<CachedChat, serde_json::Value> {
        let room = room.ok_or_else(|| serde_json::json!({"reason":"no_room"}))?;
        let (previous, mut chat) = self
            .idle
            .lock()
            .await
            .take()
            .ok_or_else(|| serde_json::json!({"reason":"no_session"}))?;
        if previous != room {
            return Err(serde_json::json!({"reason":"different_room"}));
        }
        chat.extend(messages, tools, current).await?;
        Ok(chat)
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
    config: &UzuConfig,
) -> Result<context::Loaded, ProviderError> {
    // Read from disk: a separate library engine may have installed the model since the previous turn.
    let state = engine.download_state(model).await.map_err(error)?;
    if !state.is_downloaded() {
        if !config.download_missing {
            return Err(error(format!(
                "Mirai model {} is not installed. Install it in the model library before sending a message.",
                model.name()
            )));
        }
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
    context::load(engine, model, config.context_window).await
}

fn local_chat(model: &Model) -> bool {
    model.is_on_device()
        && model.is_chat_capable()
        && model
            .backends
            .first()
            .is_some_and(|b| b.identifier == "uzu")
}

// The RoomKit channel asks synchronously, before the engine is started.
// Read the registry answer the SDK saved, without starting Metal or a download.
pub(super) fn cached_vision(config: &UzuConfig) -> Option<bool> {
    let base = config
        .cache_dir
        .as_ref()
        .map(std::path::PathBuf::from)
        .or_else(uzu::storage::default_base_path)?;
    let bytes = std::fs::read(base.join("registry.json")).ok()?;
    saved_vision(&serde_json::from_slice(&bytes).ok()?, &config.model)
}

fn saved_vision(catalogue: &serde_json::Value, id: &str) -> Option<bool> {
    catalogue
        .pointer("/response/models")?
        .as_array()?
        .iter()
        .filter(|m| {
            m.pointer("/accessibility/reference/repository/identifier")
                .and_then(serde_json::Value::as_str)
                == Some(id)
        })
        .flat_map(|m| m["specializations"].as_array().into_iter().flatten())
        .find_map(|s| match ModelSpecialization::deserialize(s) {
            Ok(ModelSpecialization::Chat { supports_vision }) => Some(supports_vision),
            _ => None,
        })
}

async fn catalogue(engine: &Engine) -> Result<Vec<ModelInfo>, ProviderError> {
    let models = engine.models().await.map_err(error)?;
    let mut catalogue = Vec::new();
    for model in models.into_iter().filter(local_chat) {
        catalogue.push(model_entry(engine, &model).await);
    }
    Ok(catalogue)
}

async fn model_entry(engine: &Engine, model: &Model) -> ModelInfo {
    let mut entry = ModelInfo::new(model.identifier.clone());
    entry.display_name = Some(model.name());
    entry.supports_vision = Some(model.is_vision_capable());
    if model.is_vision_capable() {
        entry.capabilities.push("vision".into());
    }
    match engine.chat_model_info(model).await {
        Ok(Some(info)) => {
            entry.context_window = info.context_length.map(u64::from);
            let caps = info.capabilities;
            for (enabled, tag) in [
                (caps.supports_tools, "tools"),
                (caps.requires_tools, "requires_tools"),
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
    entry
}

pub(super) struct Runtime {
    resources: RwLock<Resources>,
    closed: CancellationToken,
}

impl Runtime {
    #[cfg_attr(
        target_os = "linux",
        expect(
            clippy::unnecessary_wraps,
            reason = "the shared constructor checks the OS version on macOS"
        )
    )]
    pub(super) fn new() -> Result<Self, ProviderError> {
        #[cfg(target_os = "macos")]
        if !objc2::available!(macos = 27.0) {
            return Err(error(super::PLATFORM));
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
                    let resources = self.resources.read().await;
                    let (engine, instance, multiple, updates) = resources.instance(config, context, &mut messages).await?;
                    let room = context.room.as_ref().map(|r| r.room.id.as_str())
                        .or_else(|| context.metadata.get("uzu_session_id").and_then(|id| id.as_str()));
                    let capabilities = (updates && room.is_some()).then(|| capabilities::Capabilities::prepare(context, &mut messages)).flatten();
                    let tools = tools::Tools::for_request(&context.tools, &mut messages, capabilities.is_some());
                    let current = capabilities.as_ref();
                    let reply_index = messages.len();
                    let file = checkpoint::path(config, room);
                    let mut restored = false;
                    let (mut chat, miss) = match resources.resume(room, &mut messages, &tools, current).await {
                        Ok(chat) => (chat, None),
                        Err(reason) => {
                            let resume = if let Some(path) = file.as_deref() {
                                checkpoint::restore(path, engine, instance, &mut messages, &tools, current).await
                            } else {
                                Ok(None)
                            };
                            match resume {
                                Ok(Some(chat)) => {
                                    restored = true;
                                    (chat, None)
                                }
                                fallback => (CachedChat {
                                    session: engine.chat_with_instance(instance).await.map_err(error)?,
                                    replay: capabilities::Replay::cold(&mut messages, current),
                                }, Some(fallback.err().unwrap_or(reason))),
                            }
                        }
                    };
                    let replies = chat.session.reply_with_stream(messages, settings).await;
                    let _cancel = replies.cancel_token().into_inner().drop_guard();
                    let mut done = turn::read(&replies, &config.model, &tools, multiple, &out).await?;
                    // A compatible message history can still be re-prefilled by the SDK
                    // when its rendered tokens or image prefix differ.
                    let miss = miss.or_else(|| (done.usage.get("cache_read_input_tokens").and_then(serde_json::Value::as_u64) == Some(0))
                        .then(|| serde_json::json!({"reason":"native_reprefill"})));
                    if restored && let Some(tokens) = done.usage.get("cache_read_input_tokens").and_then(serde_json::Value::as_u64).filter(|n| *n > 0) {
                        done.metadata.insert("uzu_checkpoint_restore".into(), serde_json::json!({"cached_tokens":tokens}));
                    }
                    if let Some(reason) = miss {
                        done.metadata.insert("uzu_cache_miss".into(), reason);
                    }
                    if let Some(room) = room {
                        // EOF follows SDK history finalization and its transition back to Idle.
                        if replies.next().await.is_none() {
                            if done.finish_reason == Some(FinishReason::ToolCalls) {
                                chat.replay.tool_replies.push(reply_index);
                            } else if let Some(path) = file.as_deref()
                                && let Err(err) = checkpoint::save(path, &chat).await
                            {
                                tracing::warn!(error = %err, "Could not save Uzu session checkpoint");
                                done.metadata.insert("uzu_checkpoint_save_failed".into(), true.into());
                            }
                            *resources.idle.lock().await = Some((room.to_owned(), chat));
                        }
                    }
                    drop(resources);
                    out.give(Ok(StreamEvent::Done(done))).await;
                    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn vision_is_read_from_the_saved_registry_answer_by_repository() {
        let model = |repository: &str, specializations: serde_json::Value| {
            json!({
                "id": "catalogue:internal:name",
                "specializations": specializations,
                "accessibility": {"type": "local", "reference": {
                    "type": "mirai", "toolchain_version": "0.21.0",
                    "repository": {"identifier": repository, "commit_hash": "0"},
                }},
            })
        };
        let saved = json!({
            "backend": {"identifier": "uzu", "version": "0.21.0"},
            "response": {"metadatas": [], "models": [
                model("org/text", json!([{"type": "chat"}])),
                model("org/vision", json!([{"type": "future"}, {"type": "chat", "supports_vision": true}])),
                model("org/speech", json!([{"type": "text_to_speech"}])),
            ]},
        });
        assert_eq!(saved_vision(&saved, "org/text"), Some(false));
        assert_eq!(saved_vision(&saved, "org/vision"), Some(true));
        assert_eq!(saved_vision(&saved, "org/speech"), None);
        assert_eq!(saved_vision(&saved, "catalogue:internal:name"), None);
        // Uzu 0.7.10 and earlier saved a bare list of models.
        assert_eq!(
            saved_vision(&saved["response"]["models"], "org/vision"),
            None
        );
    }
}

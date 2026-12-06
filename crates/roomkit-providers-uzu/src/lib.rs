//! On-device text generation with Uzu on Apple Silicon.

use std::fmt;

use roomkit_ai::{
    AiContext, AiProvider, AiResponse, ModelInfo, ProviderError, ProviderErrorOptions,
    ProviderStream, TextStream,
};
use roomkit_providers_client::stream;
use serde::{Deserialize, Serialize};

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod apple;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
use apple::Runtime;
#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
enum Runtime {}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
impl Runtime {
    fn new() -> Result<Self, ProviderError> {
        Err(error(PLATFORM))
    }
}

const PLATFORM: &str = "Uzu requires an Apple Silicon Mac running macOS 27 or later";
const DEFAULT_MODEL: &str = "trymirai/Qwen3.5-0.8B-M";

fn error(message: impl fmt::Display) -> ProviderError {
    ProviderError::new(
        message.to_string(),
        ProviderErrorOptions {
            provider: "uzu".into(),
            ..Default::default()
        },
    )
}

/// Which Uzu model to download and run locally.
#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(default)]
pub struct UzuConfig {
    /// Repository ID in the Mirai catalogue.
    pub model: String,
    /// Directory for the registry and downloaded weights. Defaults to Uzu's cache.
    pub cache_dir: Option<String>,
    /// Fetch missing weights during generation. Disable for applications with a model library.
    pub download_missing: bool,
    /// Explicit context capacity in tokens. None uses the native engine recommendation.
    pub context_window: Option<u32>,
    /// Default output limit. A request's own limit takes precedence.
    pub max_tokens: u32,
}

impl Default for UzuConfig {
    fn default() -> Self {
        Self {
            model: DEFAULT_MODEL.into(),
            cache_dir: None,
            download_missing: true,
            context_window: None,
            max_tokens: 1024,
        }
    }
}

/// One downloadable chat checkpoint in the Mirai registry.
#[derive(Debug)]
pub struct ManagedModel {
    /// Repository used to select this model for inference.
    pub id: String,
    /// Other registry identifiers accepted by this checkpoint.
    pub aliases: Vec<String>,
    /// Exact checkpoint offered by the registry.
    pub revision: String,
    /// Total size of the checkpoint files.
    pub bytes: u64,
    /// Whether all files for this revision are present.
    pub installed: bool,
    /// Capability tags reported by the same model in the provider catalogue.
    pub capabilities: Vec<String>,
    /// Context capacity reported by the model.
    pub context_window: Option<u64>,
}

/// A local model shared across independent RoomKit conversations.
pub struct Uzu {
    config: UzuConfig,
    runtime: Runtime,
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    vision: std::sync::OnceLock<bool>,
}

impl Uzu {
    /// Configure a provider. The first generation downloads and loads its model.
    ///
    /// # Errors
    /// The configuration is invalid or the host cannot run the Metal backend.
    pub fn new(config: UzuConfig) -> Result<Self, ProviderError> {
        if config.model.trim().is_empty() {
            return Err(error("model must name a Uzu chat model"));
        }
        if config
            .cache_dir
            .as_ref()
            .is_some_and(|path| path.trim().is_empty())
        {
            return Err(error("cache_dir must name a directory"));
        }
        if config.context_window == Some(0) {
            return Err(error("context_window must be positive"));
        }
        if config.max_tokens == 0 {
            return Err(error("max_tokens must be positive"));
        }
        Ok(Self {
            config,
            runtime: Runtime::new()?,
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            vision: std::sync::OnceLock::new(),
        })
    }

    /// The label on failures of this provider.
    pub fn label(&self) -> &'static str {
        "uzu"
    }
}

impl fmt::Debug for Uzu {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Uzu")
            .field("model", &self.config.model)
            .finish_non_exhaustive()
    }
}

impl AiProvider for Uzu {
    fn name(&self) -> &'static str {
        self.label()
    }
    fn model_name(&self) -> &str {
        &self.config.model
    }
    fn available_models() -> Vec<ModelInfo> {
        [
            (DEFAULT_MODEL, false),
            ("trymirai/Qwen3.5-2B-M", false),
            ("trymirai/Qwen3.5-4B-M", false),
            ("trymirai/Qwen3.5-9B-M", true),
            ("trymirai/Qwen4-35B-A3B-M", true),
        ]
        .into_iter()
        .map(|(id, vision)| {
            let mut info = ModelInfo::new(id);
            info.supports_vision = Some(vision);
            info
        })
        .collect()
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    fn supports_vision(&self) -> bool {
        *self.vision.get_or_init(|| {
            apple::cached_vision(&self.config)
                .or_else(|| self.catalog_entry().and_then(|m| m.supports_vision))
                // Before the first registry refresh, allow an unknown checkpoint
                // to receive images. Generation checks the actual model before loading it.
                .unwrap_or(true)
        })
    }
    fn context_window(&self) -> Option<u64> {
        self.config.context_window.map(u64::from)
    }
    fn supports_streaming(&self) -> bool {
        true
    }
    fn supports_response_schema(&self) -> bool {
        true
    }
    fn supports_structured_streaming(&self) -> bool {
        true
    }
    async fn generate(&self, request: &AiContext) -> Result<AiResponse, ProviderError> {
        stream::whole(self.generate_structured_stream(request)).await
    }
    fn generate_stream<'a>(&'a self, request: &'a AiContext) -> TextStream<'a> {
        stream::text(self.generate_structured_stream(request))
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    fn generate_structured_stream<'a>(&'a self, request: &'a AiContext) -> ProviderStream<'a> {
        roomkit_ai::checked_stream(
            self.runtime.events(&self.config, request),
            request,
            "uzu",
            |_| None,
        )
    }
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    fn generate_structured_stream<'a>(&'a self, _: &'a AiContext) -> ProviderStream<'a> {
        match self.runtime {}
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        self.runtime.models(&self.config).await
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    async fn close(&self) {
        self.runtime.close().await;
    }
}

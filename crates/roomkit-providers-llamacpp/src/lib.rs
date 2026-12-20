//! Models served by a managed llama.cpp process or an existing HTTP server.

mod binary;
mod child_env;
mod classifier;
mod config;
pub use classifier::LlamaCppClassifier;
mod diagnostics;
mod install;
mod loader;
mod server;
#[cfg(feature = "voice")]
mod stt;
#[cfg(feature = "voice")]
mod tts;
#[cfg(feature = "vision")]
mod vision;
#[cfg(feature = "voice")]
pub use stt::LlamaCppSttProvider;
#[cfg(feature = "voice")]
pub use tts::LlamaCppTtsProvider;

pub use config::LlamaCppConfig;

use futures_util::{TryStreamExt, stream};
use roomkit_ai::{
    AiContext, AiProvider, AiResponse, ModelInfo, ProviderError, ProviderErrorOptions,
    ProviderStream, TextStream, schema_for_generate,
};
use roomkit_providers_openai::{OpenAi, OpenAiConfig};
use std::{
    fmt,
    net::{Ipv4Addr, TcpListener},
    sync::Arc,
};

const PROVIDER: &str = "llamacpp";

fn error(message: impl Into<String>) -> ProviderError {
    ProviderError::new(
        message,
        ProviderErrorOptions {
            provider: PROVIDER.into(),
            ..Default::default()
        },
    )
}

#[derive(Clone)]
enum Server {
    Managed(Arc<server::Server>),
    External(String),
}

/// A llama.cpp model. Managed instances share their process with their clones.
#[derive(Clone)]
pub struct LlamaCpp {
    wire: OpenAi,
    server: Server,
    #[cfg(feature = "replay")]
    replay: bool,
}

impl LlamaCpp {
    /// Configure the server without installing a binary or loading a model.
    ///
    /// # Errors
    /// Invalid settings, no available local port, or an unavailable HTTP client.
    pub fn new(config: LlamaCppConfig) -> Result<Self, ProviderError> {
        Self::from_host(config, None)
    }

    /// Use a model alias served by an existing llama.cpp HTTP API.
    /// The first request connects to the server. Its operator controls the process.
    ///
    /// # Errors
    /// The URL or model is invalid, or the HTTP client could not be built.
    pub fn connect(base_url: &str, model: &str) -> Result<Self, ProviderError> {
        let base = roomkit_providers_client::endpoint::joined(base_url, "")
            .map_err(|_| error("invalid llama.cpp API base URL"))?;
        if roomkit_providers_client::endpoint::has_user_information(&base) {
            return Err(error("the llama.cpp URL must not contain credentials"));
        }
        if model.trim().is_empty() {
            return Err(error("a llama.cpp model alias is required"));
        }
        let config = LlamaCppConfig::new(model);
        let wire =
            OpenAi::for_llamacpp_endpoint(chat_config(&config), base_url, config.enable_thinking)?;
        Ok(Self {
            wire,
            server: Server::External(base_url.to_owned()),
            #[cfg(feature = "replay")]
            replay: false,
        })
    }

    /// Configure the child of a host whose packager redirected its shared-library paths.
    ///
    /// # Errors
    /// The same configuration and client failures as [`Self::new`].
    #[doc(hidden)]
    pub fn from_host(
        config: LlamaCppConfig,
        bundle: Option<std::path::PathBuf>,
    ) -> Result<Self, ProviderError> {
        config.validate()?;
        let port = match config.port {
            Some(port) => port,
            None => TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
                .and_then(|s| s.local_addr())
                .map_err(|e| error(format!("cannot allocate a loopback port: {e}")))?
                .port(),
        };
        // llama-server can close its HTTP/1.1 socket just after the final
        // stream chunk. An immediate tool result can otherwise race that
        // close and be sent on a socket the server has stopped reading.
        let mut chat = chat_config(&config);
        chat.default_headers = Some([("Connection".into(), "close".into())].into());
        let wire = OpenAi::for_llamacpp(chat, port, config.enable_thinking)?;
        Ok(Self {
            wire,
            #[cfg(feature = "replay")]
            replay: false,
            server: Server::Managed(Arc::new(server::Server::new(config, port, bundle))),
        })
    }

    /// The name carried by this provider's errors.
    pub fn label(&self) -> &'static str {
        PROVIDER
    }

    /// The configured OpenAI-compatible API base.
    pub fn base_url(&self) -> String {
        match &self.server {
            Server::Managed(server) => format!("http://127.0.0.1:{}/v1", server.port),
            Server::External(base) => base.clone(),
        }
    }

    /// Download missing resources and wait for the server to become ready.
    /// Concurrent calls share managed startup. External instances have no startup work.
    ///
    /// # Errors
    /// The binary or model could not be loaded or the server did not become ready.
    pub async fn start(&self) -> Result<(), ProviderError> {
        #[cfg(feature = "replay")]
        if self.replay {
            return Ok(());
        }
        match &self.server {
            Server::Managed(server) => server.start().await,
            Server::External(_) => Ok(()),
        }
    }

    /// Route a wire fixture to its loopback fake without starting a child.
    ///
    /// # Errors
    /// The replay target is not on loopback.
    #[cfg(feature = "replay")]
    #[doc(hidden)]
    pub fn replaying(
        mut self,
        address: std::net::SocketAddr,
        clock: f64,
    ) -> Result<(Self, roomkit_providers_client::ReplayWaits), ProviderError> {
        let (wire, waits) = self.wire.replaying(address, clock)?;
        self.wire = wire;
        self.replay = true;
        Ok((self, waits))
    }

    async fn prepare(&self, request: &AiContext) -> Result<(), ProviderError> {
        schema_for_generate(
            request,
            self.supports_response_schema(),
            self.supports_response_schema_with_tools(),
            self.name(),
        )?;
        self.start().await
    }
}

fn chat_config(config: &LlamaCppConfig) -> OpenAiConfig {
    // The reference local server client uses this sentinel on unauthenticated endpoints.
    let mut http = OpenAiConfig::new("none", &config.model);
    http.vision = !roomkit_providers_openai::is_glimmer_15(&config.model)
        || config.extra_args.iter().any(|arg| {
            matches!(arg.as_str(), "--mmproj" | "--mmproj-url") || arg.starts_with("--mmproj=")
        });
    http.max_tokens = Some(config.max_tokens);
    http.timeout = config.timeout;
    http
}

impl fmt::Debug for LlamaCpp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LlamaCpp")
            .field(
                "endpoint",
                &roomkit_providers_client::endpoint::shown_url(&self.base_url()),
            )
            .finish_non_exhaustive()
    }
}

impl AiProvider for LlamaCpp {
    fn name(&self) -> &'static str {
        self.label()
    }
    fn model_name(&self) -> &str {
        self.wire.model_name()
    }
    fn supports_vision(&self) -> bool {
        self.wire.supports_vision()
    }
    fn supports_streaming(&self) -> bool {
        true
    }
    fn supports_structured_streaming(&self) -> bool {
        true
    }
    fn supports_response_schema(&self) -> bool {
        self.wire.supports_response_schema()
    }
    fn supports_response_schema_with_tools(&self) -> bool {
        self.wire.supports_response_schema_with_tools()
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        self.start().await?;
        self.wire.list_models().await
    }
    async fn generate(&self, request: &AiContext) -> Result<AiResponse, ProviderError> {
        self.prepare(request).await?;
        self.wire.generate(request).await
    }
    fn generate_stream<'a>(&'a self, request: &'a AiContext) -> TextStream<'a> {
        roomkit_providers_client::stream::text(self.generate_structured_stream(request))
    }
    fn generate_structured_stream<'a>(&'a self, request: &'a AiContext) -> ProviderStream<'a> {
        Box::pin(
            stream::once(async move {
                self.prepare(request).await?;
                Ok::<_, ProviderError>(self.wire.generate_structured_stream(request))
            })
            .try_flatten(),
        )
    }
    async fn close(&self) {
        if let Server::Managed(server) = &self.server {
            server.close().await;
        }
    }
}

/// The README's example, compiled with the crate's documentation tests:
/// what it says of the crate's names stays true.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;

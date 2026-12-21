//! The provider: `OpenAI`'s Chat Completions, and the servers that speak
//! it behind a base URL, a vendor's with rules of its own among them.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderName, HeaderValue};
use roomkit_ai::{
    AiContext, AiProvider, AiResponse, FinishReason, FirstToken, ModelInfo, ProviderError,
    ProviderStream, StreamDone, TextStream, checked_stream, listing,
};
use roomkit_providers_client::catalogue;
use roomkit_providers_client::endpoint::joined;
use roomkit_providers_client::retry::{Past, Rule};
use roomkit_providers_client::stream::timed;
use roomkit_providers_client::{Call, Client, Exit, Settings, Timeouts, TokenSource, tried_again};

use self::build::{exit_of, headers_of, own_endpoint};
use crate::HttpTransport;
use crate::answer;
use crate::config::{OpenAiApi, OpenAiConfig};
use crate::endpoint::OPENAI_BASE_URL;
use crate::failure::{self, Failure};
use crate::models;
use crate::request::Asked;
use crate::responses;
use crate::stream;
use crate::vendor::Vendor;

mod build;

/// The header an Azure resource reads its key from.
const AZURE_KEY: HeaderName = HeaderName::from_static("api-key");

/// Where the retry rule of Python's openai SDK stands: a server may ask for
/// a wait of two minutes at most, and an answer that asks for more is
/// final.
pub(crate) const RETRY: Rule = Rule {
    longest_asked: 120.0,
    past_it: Past::Final,
};

/// What a request asks for.
const JSON: &str = "application/json";

/// An AI provider for `OpenAI`'s Chat Completions, and for the servers that
/// speak it behind a base URL: Python's `OpenAIAIProvider`.
///
/// It answers a request whole ([`generate`](AiProvider::generate)) or as a
/// stream, of events
/// ([`generate_structured_stream`](AiProvider::generate_structured_stream))
/// or of text ([`generate_stream`](AiProvider::generate_stream)), and lists
/// the models its endpoint serves ([`list_models`](AiProvider::list_models)).
/// A request is sent to the base URL of the [configuration](OpenAiConfig),
/// `OpenAI`'s own when it names none, with the configuration's key as its
/// bearer token.
///
/// # Streams
///
/// A stream is pulled: nothing is sent before it is first polled, and the
/// answer is read only as its events are taken. Dropping the stream stops
/// the request: its connection is closed, whatever was left of the answer.
/// A failure is the stream's last item; what was read before it was handed
/// on first. A request is tried again, as the configuration allows, until
/// the head of its answer came, never after: a stream that fails under way
/// fails, and the failure says whether a new request may succeed.
///
/// # What it guarantees
///
/// - no failure's text repeats a secret of the configuration or of the
///   request that a server's answer holds, as it is or as the code that
///   builds the failure writes it again: the key, the value of a default
///   header, the user information of the base URL, and the key a host
///   lends one request
///   ([`API_KEY_METADATA_KEY`](roomkit_ai::API_KEY_METADATA_KEY)),
///   which the provider does not send. This holds whatever built the
///   failure. A secret shorter than 8 characters is not searched for, and
///   one a server itself sends back in another form cannot be recognised;
///   the `Debug` forms print none;
/// - a failure repeats of a server's answer only what an error object says
///   of itself (its message, its type, its code), or a value a reader
///   refuses, on one line, without a control character or a character that
///   shows nothing, its message within 500 characters; a body that is no
///   JSON is never repeated;
/// - every size a server controls is bounded: an answer read whole past
///   4 MiB fails the request; a stream fails at a line or an event past
///   1 MiB and past 256 MiB in all, past 1,024 calls, and at a call's
///   arguments or a refusal past 4 MiB;
/// - a redirect is not followed, a proxy's own among them, and no
///   compressed answer is asked for;
/// - the environment is read once, when the provider is built, for the
///   network of its host and nothing else: the proxies `HTTP_PROXY`,
///   `HTTPS_PROXY`, `ALL_PROXY` and `NO_PROXY` name, and the certificate
///   authorities `SSL_CERT_FILE` or `SSL_CERT_DIR` name, the system's
///   otherwise, as Python's client reads them. No key and no URL is read
///   from it. A proxy's credentials appear in no failure;
/// - the timeouts are the configuration's: `connect_timeout` to connect,
///   `timeout` for the head of an answer and between two reads of its body,
///   which also ends a stream that stalls.
///
/// A base URL that holds user information is sent with it as Basic
/// credentials, in place of the key, as Python's client sends it. A base
/// URL for which Python's client and this one would not send the same
/// request is refused when the provider is built. The crate's README says
/// each of these in full.
#[derive(Clone)]
pub struct OpenAi {
    pub(crate) config: Arc<OpenAiConfig>,
    /// Where a generation is asked: the path of the configured API.
    pub(crate) chat: reqwest::Url,
    /// Where the models are listed.
    pub(crate) models: reqwest::Url,
    pub(crate) headers: HeaderMap,
    /// The client every request is sent with: its tries, its timeouts and
    /// the bounds of what it reads.
    pub(crate) client: Client,
    /// The vendor whose rules it applies: `OpenAI`'s, or those of a
    /// vendor's own provider.
    vendor: Vendor,
    /// Whether it talks to its vendor's own endpoint.
    own_endpoint: bool,
    left_out_warned: Arc<AtomicBool>,
    /// Where every failure leaves, cleaned of the configuration's secrets:
    /// the failure of a generation with its request, whose own key it is
    /// then cleaned of too.
    pub(crate) exit: Arc<Exit>,
}

impl OpenAi {
    /// The provider for `config`.
    ///
    /// # Errors
    ///
    /// A failure before any request: a base URL that is no `http` or
    /// `https` URL, or that has a query or a fragment, which the path of
    /// the API cannot follow; a default header that is no HTTP header; an
    /// environment whose proxy variables do not read or name a proxy that
    /// is neither `http` nor `https`, or whose `SSL_CERT_FILE` names a file
    /// that holds no certificate; or a client that could not be built.
    pub fn new(config: OpenAiConfig) -> Result<Self, ProviderError> {
        Self::for_vendor(config, Vendor::OpenAi)
    }

    /// Send each attempt, including model listings and streamed requests,
    /// through a trusted HTTP transport. It receives the authenticated
    /// request. A refusal stops delivery without a fallback.
    ///
    /// # Errors
    /// As for [`Self::new`], except that proxy variables are ignored.
    pub fn with_transport(
        config: OpenAiConfig,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, ProviderError> {
        Self::routed(config, Vendor::OpenAi, Some(transport))
    }

    /// Chat Completions for a managed llama.cpp server on this machine.
    /// Applies its chat template settings, including on turns that use tools.
    ///
    /// # Errors
    /// The HTTP client could not be built.
    pub fn for_llamacpp(
        config: OpenAiConfig,
        port: u16,
        enable_thinking: Option<bool>,
    ) -> Result<Self, ProviderError> {
        Self::for_llamacpp_endpoint(
            config,
            &format!("http://127.0.0.1:{port}/v1"),
            enable_thinking,
        )
    }

    /// Chat Completions at an explicitly configured llama.cpp API base.
    ///
    /// # Errors
    /// Returns a configuration error for an invalid URL or HTTP client.
    pub fn for_llamacpp_endpoint(
        mut config: OpenAiConfig,
        base_url: &str,
        enable_thinking: Option<bool>,
    ) -> Result<Self, ProviderError> {
        config.base_url = Some(base_url.to_owned());
        Self::for_vendor(config, Vendor::LlamaCpp { enable_thinking })
    }

    pub(crate) fn for_vendor(config: OpenAiConfig, vendor: Vendor) -> Result<Self, ProviderError> {
        Self::routed(config, vendor, None)
    }

    pub(crate) fn routed(
        config: OpenAiConfig,
        vendor: Vendor,
        transport: Option<Arc<dyn HttpTransport>>,
    ) -> Result<Self, ProviderError> {
        Self::built(config, vendor, transport)
            .map_err(|failure| Exit::unbuilt(vendor.provider(), &failure))
    }

    /// An Azure deployment's provider (Python's `AzureAIProvider`):
    /// `config`'s base URL the resource's, its model the deployment, each
    /// request asking `api_version` and carrying the key in `api-key`.
    pub(crate) fn for_azure(
        config: OpenAiConfig,
        api_version: &str,
        transport: Option<Arc<dyn HttpTransport>>,
    ) -> Result<Self, ProviderError> {
        let vendor = Vendor::Azure;
        let built = Self::built_for_azure(config, api_version, transport);
        built.map_err(|failure| Exit::unbuilt(vendor.provider(), &failure))
    }

    fn built(
        config: OpenAiConfig,
        vendor: Vendor,
        transport: Option<Arc<dyn HttpTransport>>,
    ) -> Result<Self, Failure> {
        let base_url = config.base_url.as_deref().unwrap_or(OPENAI_BASE_URL);
        let chat = joined(base_url, config.api.path())?;
        let models = joined(base_url, vendor.listing_path())?;
        let headers = headers_of(&config, &chat)?;
        Self::assembled(config, vendor, chat, models, headers, transport)
    }

    fn built_for_azure(
        config: OpenAiConfig,
        api_version: &str,
        transport: Option<Arc<dyn HttpTransport>>,
    ) -> Result<Self, Failure> {
        let base_url = config.base_url.as_deref().unwrap_or_default();
        let deployment = format!("/openai/deployments/{}/chat/completions", config.model);
        let mut chat = joined(base_url, &deployment)?;
        let mut models = joined(base_url, "/openai/models")?;
        for url in [&mut chat, &mut models] {
            url.query_pairs_mut()
                .append_pair("api-version", api_version);
        }
        let mut headers = headers_of(&config, &chat)?;
        headers.remove(AUTHORIZATION);
        let key = HeaderValue::from_str(&config.api_key);
        let mut key = key.map_err(|_| Failure::unbuilt("its key cannot go in a header"))?;
        key.set_sensitive(true);
        headers.insert(AZURE_KEY, key);
        Self::assembled(config, Vendor::Azure, chat, models, headers, transport)
    }

    fn assembled(
        config: OpenAiConfig,
        vendor: Vendor,
        chat: reqwest::Url,
        models: reqwest::Url,
        headers: HeaderMap,
        transport: Option<Arc<dyn HttpTransport>>,
    ) -> Result<Self, Failure> {
        let settings = Settings {
            timeouts: Timeouts::new(config.timeout, config.connect_timeout)?,
            max_retries: config.max_retries,
            retry: RETRY,
            refused: failure::status,
            tried_again: tried_again!("roomkit::providers::openai"),
        };
        let client = if let Some(transport) = transport {
            Client::with_transport(settings, transport)
        } else {
            match vendor {
                Vendor::MuseInference | Vendor::LlamaCpp { .. } => Client::direct(settings),
                Vendor::OpenAi
                | Vendor::Kimi
                | Vendor::MiniMax
                | Vendor::DeepSeek { .. }
                | Vendor::Xai
                | Vendor::Cerebras { .. }
                | Vendor::Qwen { .. }
                | Vendor::Meta
                | Vendor::Bedrock
                | Vendor::Vercel
                | Vendor::OpenRouter
                | Vendor::LiteLlm
                | Vendor::Azure
                | Vendor::Vllm => Client::new(settings),
            }
        }?;
        let exit = exit_of(&config, vendor, &client, &chat);
        Ok(Self {
            vendor,
            own_endpoint: own_endpoint(&config, vendor, &chat),
            config: Arc::new(config),
            chat,
            models,
            headers,
            client,
            left_out_warned: Arc::new(AtomicBool::new(false)),
            exit: Arc::new(exit),
        })
    }

    /// The call that asks a completion, the body of its request `body`.
    pub(crate) fn asking<'a>(&'a self, body: &'a [u8]) -> Call<'a> {
        Call {
            url: &self.chat,
            headers: &self.headers,
            body: Some(body),
            token: self.token(),
        }
    }

    /// The host's source of the bearer a request carries, in place of the
    /// key's: none when a configured header is the request's
    /// `Authorization`, which replaces the key's bearer and a token's alike.
    fn token(&self) -> Option<&dyn TokenSource> {
        let configured = self.config.default_headers.iter().flatten();
        let mut names = configured.map(|(name, _)| name.as_str());
        if names.any(|name| name.eq_ignore_ascii_case(AUTHORIZATION.as_str())) {
            return None;
        }
        self.config.token_source.as_deref()
    }

    /// The call that asks the models the endpoint lists.
    fn asking_the_models(&self) -> Call<'_> {
        Call {
            url: &self.models,
            headers: &self.headers,
            body: None,
            token: self.token(),
        }
    }

    /// The URL the provider asks its completions at.
    #[cfg(test)]
    pub(crate) fn endpoint(&self) -> &reqwest::Url {
        &self.chat
    }

    /// Sends the requests to `address` instead, over plain HTTP, each to
    /// the path it had and with the user information it had: a test's fake
    /// of the endpoint. What the provider knows of its endpoint stays what
    /// its configuration says.
    #[cfg(test)]
    pub(crate) fn point_at(&mut self, address: std::net::SocketAddr) {
        let urls = [&mut self.chat, &mut self.models];
        let moved = self.client.pointed_at(urls, address);
        assert!(moved, "the endpoint is pointed at the fake");
    }

    /// The provider as a replay of recorded cases drives it, outside this
    /// crate's tests: its requests go to `fake`, a local fake of its
    /// endpoint, over plain HTTP, each to the path it had and with the user
    /// information it had; a `retry-after` date is read against `clock`, in
    /// seconds since 1970; and no wait is taken between two tries: each is
    /// kept, in the waits returned. What the provider knows of its endpoint
    /// stays what its configuration says.
    ///
    /// # Errors
    ///
    /// A `fake` that is no loopback address: a replay sends nothing off the
    /// machine.
    #[cfg(feature = "replay")]
    #[doc(hidden)]
    pub fn replaying(
        mut self,
        fake: std::net::SocketAddr,
        clock: f64,
    ) -> Result<(Self, ReplayWaits), ProviderError> {
        let moved = roomkit_providers_client::replayed_at([&mut self.chat, &mut self.models], fake);
        moved.map_err(|failure| self.exit.leave(&failure))?;
        let waits = self.client.replaying(clock);
        Ok((self, waits))
    }

    /// The vendor whose rules the provider applies.
    pub(crate) fn vendor(&self) -> Vendor {
        self.vendor
    }

    /// The configured model's entry in the vendor's catalogue, wherever its
    /// endpoint: a vendor's provider reads its own catalogue whatever the
    /// URL, as Python's `catalog_entry`.
    fn vendor_entry(&self) -> Option<&'static ModelInfo> {
        catalogue::entry(self.vendor.models(), &self.config.model)
    }

    /// What a request is written for.
    pub(crate) fn asked(&self) -> Asked<'_> {
        let official = self.vendor == Vendor::OpenAi && self.own_endpoint;
        Asked {
            config: &self.config,
            vendor: self.vendor,
            provider: self.vendor.provider(),
            entry: models::entry(&self.config.model).filter(|_| official),
            vendor_entry: self.vendor_entry(),
            own_endpoint: self.own_endpoint,
            left_out_warned: &self.left_out_warned,
        }
    }

    /// One whole answer: the request, tried again as the configuration
    /// allows, and the response read from the answer. Asked whole, the
    /// answer is its first token as it arrives, whatever it holds, as
    /// Python's `_complete` records it; one that fails records nothing.
    async fn answer(&self, request: &AiContext) -> Result<AiResponse, Failure> {
        let body = self.asked().body(request, false)?;
        let body = serde_json::to_vec(&body).map_err(|_| Failure::unwritten())?;
        let mut first = FirstToken::start(self.name(), &self.config.model);
        let (answer, json) = self.client.send(self.asking(&body)).await?;
        first.seen();
        answer::read(&answer, json, request, &self.config.model, self.vendor)
    }

    /// One whole answer on the Responses API: its stream read to its end.
    async fn streamed_whole(&self, request: &AiContext) -> Result<AiResponse, ProviderError> {
        let events = self.generate_structured_stream(request);
        let unended = || {
            let failure = Failure::unreadable("the response ended before its done event");
            self.exit.leave_for(request, &failure)
        };
        responses::whole(events).await?.ok_or_else(unended)
    }

    /// Read the IDs and optional metadata published by this endpoint.
    async fn live_models(&self) -> Result<Vec<ModelInfo>, Failure> {
        let (page, json) = self.client.send(self.asking_the_models()).await?;
        let no_page =
            || Failure::unreadable("the model listing is no page of models with their ids");
        let now = self.client.now();
        let listed = json.then(|| self.vendor.listed(&page, now)).flatten();
        listed.ok_or_else(no_page)
    }
}

/// Why a constrained answer was withheld: the refusal its deltas carried,
/// or a content filter's stop (Python's `_streamed_refusal`).
fn refusal(done: &StreamDone) -> Option<String> {
    let refused = done.metadata.get("refusal");
    let refused = refused.and_then(serde_json::Value::as_str);
    if let Some(refused) = refused.filter(|refused| !refused.is_empty()) {
        return Some(refused.to_owned());
    }
    let filtered = done.finish_reason == Some(FinishReason::ContentFilter);
    filtered.then(|| "content_filter".to_owned())
}

impl OpenAi {
    /// The name the provider's failures carry: Python's `provider`.
    #[must_use]
    pub fn label(&self) -> &'static str {
        self.vendor.provider()
    }
}

impl AiProvider for OpenAi {
    /// What the provider is called: the name of Python's class, which
    /// `AIProvider.name` answers, or the name a vendor's provider gives
    /// itself.
    fn name(&self) -> &'static str {
        self.vendor.name()
    }

    fn model_name(&self) -> &str {
        &self.config.model
    }

    /// Whether the configured model takes images, as Python's provider
    /// answers it: what the catalogue says of the model, whatever the
    /// endpoint; for a model it does not know, yes behind a base URL, where
    /// the server decides what its model reads, and on `OpenAI`'s own
    /// endpoint by how the model's name starts. The configuration's
    /// `vision` states it where none of these does: `true` answers yes. A
    /// vendor's provider answers by its own catalogue and its own rule.
    fn supports_vision(&self) -> bool {
        if self.config.vision {
            return true;
        }
        let base_url = self.config.base_url.as_deref();
        let entry = self.vendor_entry();
        self.vendor.sees_images(entry, &self.config.model, base_url)
    }

    /// `OpenAI`'s curated catalogue, Python's.
    fn available_models() -> Vec<ModelInfo> {
        models::models().to_vec()
    }

    /// The configured model's entry in its vendor's catalogue.
    fn catalog_entry(&self) -> Option<ModelInfo> {
        self.vendor_entry().cloned()
    }

    fn supports_response_schema(&self) -> bool {
        self.asked().supports_response_schema()
    }

    /// The most tools one request may declare (RFC §6.7): `OpenAI`'s 128 on
    /// its own endpoint, on Chat Completions and Responses alike; none
    /// behind another base URL nor for a vendor stating none, as Python's
    /// `max_tools` reads its endpoint.
    fn max_tools(&self) -> Option<usize> {
        self.vendor.max_tools().filter(|_| self.own_endpoint)
    }

    fn supports_response_schema_with_tools(&self) -> bool {
        self.asked().supports_response_schema_with_tools()
    }

    /// Ask the endpoint for its models with `GET /models`.
    /// Backfill missing fields by exact ID while retaining new models and
    /// each vendor's existing filters.
    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        // A vendor that publishes no listing: its catalogue is what an
        // account reaches, and nothing is asked.
        if self.vendor.lists_its_catalogue() {
            return Ok(self.vendor.models().to_vec());
        }
        self.vendor.check_credentials(&self.config.api_key)?;
        let live = self.live_models().await;
        let live = live.map_err(|failure| self.exit.leave(&failure))?;
        let listed = listing(live, self.vendor.models());
        let kept = |model: &ModelInfo| self.vendor.keeps_listed(&model.id);
        Ok(listed.into_iter().filter(kept).collect())
    }

    fn supports_streaming(&self) -> bool {
        true
    }

    fn supports_structured_streaming(&self) -> bool {
        true
    }

    /// One whole answer. Its failure leaves with `request`: the key a host
    /// lends the request, which the provider does not send, is in no
    /// failure either.
    async fn generate(&self, request: &AiContext) -> Result<AiResponse, ProviderError> {
        if self.config.api == OpenAiApi::Responses {
            return self.streamed_whole(request).await;
        }
        let answered = self.answer(request).await;
        answered.map_err(|failure| self.exit.leave_for(request, &failure))
    }

    /// The text of [`generate_structured_stream`], as it comes: its
    /// reasoning, its calls and its end are left out.
    ///
    /// [`generate_structured_stream`]: AiProvider::generate_structured_stream
    fn generate_stream<'a>(&'a self, request: &'a AiContext) -> TextStream<'a> {
        roomkit_providers_client::stream::text(self.generate_structured_stream(request))
    }

    /// The events of one generation, as they come: the text and the
    /// reasoning (a `<think>` block that opens the answer, or a reasoning
    /// field), the composition of each call, then the whole calls and the
    /// done event. An answer constrained by a response schema is checked
    /// before its done event, which its failure replaces. A failure leaves
    /// with `request`, as that of [`generate`](AiProvider::generate). The
    /// time to its first text or reasoning is recorded on the way.
    fn generate_structured_stream<'a>(&'a self, request: &'a AiContext) -> ProviderStream<'a> {
        let events = stream::events(self, request);
        let events = timed(events, self.name(), &self.config.model);
        let checked = checked_stream(events, request, self.vendor.provider(), refusal);
        roomkit_providers_client::stream::leaving(checked, &self.exit, request)
    }
}

/// The waits a replayed provider did not take between its tries (see
/// `OpenAi::replaying`).
#[cfg(feature = "replay")]
#[doc(hidden)]
pub use roomkit_providers_client::ReplayWaits;

impl fmt::Debug for OpenAi {
    /// The configuration's `Debug` form: neither the key nor what a base
    /// URL holds beside its scheme, host and port.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenAi")
            .field("config", &self.config)
            .field("vendor", &self.vendor)
            .field("own_endpoint", &self.own_endpoint)
            .field("timeouts", &self.client.timeouts())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests;

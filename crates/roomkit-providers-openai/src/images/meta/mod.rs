//! Meta's image provider (RFC §25): Python's `MetaImageProvider`, on Muse
//! Image, a generation (`POST /v1/images/generations`) or an edit (`POST
//! /v1/images/edits`), both JSON, on the shared client.
//!
//! Image 1.0 takes a ratio, tool settings and reasoning controls. Image 2.0
//! takes exact pixel dimensions and no tool settings. Both use a single
//! billable attempt and request inline results.

mod config;

use std::sync::{Arc, LazyLock};

use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use roomkit::model::Metadata;
use roomkit_ai::image::{
    GenerateOptions, GenerateWithOptionsOptions, ImageCatalogEntry, ImageError, ImageOptions,
    ImageProvider, ImageRequestError, ImageResult, ImageThinkingLevel, ParseDataUriOptions,
    PayloadMimeTypeOptions, parse_data_uri, parse_size, payload_mime_type, to_data_uri,
};
use roomkit_ai::{AiImagePart, ProviderError, ProviderErrorOptions};
use roomkit_providers_client::endpoint::{has_user_information, joined};
use roomkit_providers_client::retry::{Past, Rule};
use roomkit_providers_client::{Call, Client, Exit, Failure, Settings, Timeouts, tried_again};
use serde::Serialize;
use serde_json::{Map, Value, json};

pub use self::config::MetaImageConfig;
use super::common;

/// The name of the provider's failures.
const PROVIDER: &str = "meta";

/// The most bytes of an answer read: ten images, as base64.
const ANSWER_LIMIT: usize = 512 * 1024 * 1024;

/// No answer is waited for again: the provider makes one try.
const RETRY: Rule = Rule {
    longest_asked: 0.0,
    past_it: Past::Final,
};

/// The members the SDK's `images.generate` takes, in the order it writes
/// them (openai 3.60). A generation's other members, Meta's own, ride the
/// SDK's extra body, after them.
const SDK_ORDER: [&str; 19] = [
    "model",
    "stream",
    "prompt",
    "background",
    "complexity",
    "frame_count",
    "frame_duration_ms",
    "moderation",
    "n",
    "output_compression",
    "output_format",
    "partial_images",
    "quality",
    "response_format",
    "safety_identifier",
    "size",
    "style",
    "svg",
    "user",
];

const IMAGE_2: &str = "muse-image-2.0";

/// Meta's image catalogue, maintained alongside the wire implementation.
static CATALOGUE: LazyLock<Vec<ImageCatalogEntry>> = LazyLock::new(|| {
    let written: Value =
        serde_json::from_str(include_str!("../../../catalog/meta_images.json")).unwrap_or_default();
    let models = written.get("models").cloned().unwrap_or_default();
    serde_json::from_value(models).unwrap_or_default()
});

/// Meta's image provider: Python's `MetaImageProvider`. A request with
/// reference images is an edit, which Meta serves at another endpoint: the
/// provider absorbs it (RFC §25.4).
#[derive(Clone)]
pub struct MetaImage {
    config: Arc<MetaImageConfig>,
    generations: reqwest::Url,
    edits: reqwest::Url,
    headers: HeaderMap,
    client: Client,
    exit: Arc<Exit>,
}

impl std::fmt::Debug for MetaImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MetaImage")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl MetaImage {
    /// The provider for `config`.
    ///
    /// # Errors
    ///
    /// A failure before any request: a base URL that is no `http` or
    /// `https` URL, a key that can go in no header, or a client that could
    /// not be built.
    pub fn new(config: MetaImageConfig) -> Result<Self, ProviderError> {
        Self::built(config, None).map_err(|failure| Exit::unbuilt(PROVIDER, &failure))
    }

    /// Use a trusted host transport for every authenticated image request.
    ///
    /// # Errors
    /// Returns the same configuration failures as [`Self::new`].
    pub fn with_transport(
        config: MetaImageConfig,
        transport: Arc<dyn roomkit_providers_client::HttpTransport>,
    ) -> Result<Self, ProviderError> {
        Self::built(config, Some(transport)).map_err(|failure| Exit::unbuilt(PROVIDER, &failure))
    }

    fn built(
        config: MetaImageConfig,
        transport: Option<Arc<dyn roomkit_providers_client::HttpTransport>>,
    ) -> Result<Self, Failure> {
        let generations = joined(&config.base_url, "/images/generations")?;
        let edits = joined(&config.base_url, "/images/edits")?;
        let headers = headers_of(&config, &generations)?;
        let settings = Settings {
            timeouts: Timeouts::new(config.timeout, config.connect_timeout)?,
            max_retries: 0,
            retry: RETRY,
            refused: common::sdk_refusal,
            tried_again: tried_again!("roomkit::providers::meta"),
        };
        let mut client = match transport {
            Some(host) => Client::with_transport(settings, host)?,
            None => Client::new(settings)?,
        };
        client.read_up_to(ANSWER_LIMIT, ANSWER_LIMIT);
        let exit = client.exit(PROVIDER, [config.api_key.clone()], [], &generations);
        Ok(Self {
            config: Arc::new(config),
            generations,
            edits,
            headers,
            client,
            exit: Arc::new(exit),
        })
    }

    /// Sends the requests to `address` instead, over plain HTTP, each to the
    /// path it had: a test's fake of the endpoint.
    #[cfg(test)]
    pub(crate) fn point_at(&mut self, address: std::net::SocketAddr) {
        let urls = [&mut self.generations, &mut self.edits];
        let moved = self.client.pointed_at(urls, address);
        assert!(moved, "the endpoint is pointed at the fake");
    }

    /// The provider as a replay of recorded cases drives it, outside this
    /// crate's tests: its requests go to `fake`, a local fake of its
    /// endpoint, over plain HTTP, each to the path it had; its clock is set
    /// to `clock`, in seconds since 1970. It makes one try, so it keeps no
    /// wait.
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
    ) -> Result<(Self, roomkit_providers_client::ReplayWaits), ProviderError> {
        let urls = [&mut self.generations, &mut self.edits];
        let moved = roomkit_providers_client::replayed_at(urls, fake);
        moved.map_err(|failure| self.exit.leave(&failure))?;
        let waits = self.client.replaying(clock);
        Ok((self, waits))
    }

    /// The one request of `body` to `url`: the answer it came back with.
    async fn answered(&self, url: &reqwest::Url, body: &[u8]) -> Result<Value, ProviderError> {
        let call = Call {
            url,
            headers: &self.headers,
            body: Some(body),
            token: None,
        };
        let (answer, _) = self
            .client
            .send(call)
            .await
            .map_err(|failure| common::failed(&self.exit, &failure))?;
        serde_json::from_slice(&answer)
            .map_err(|error| self.exit.leave(&Failure::malformed(&error)))
    }

    /// Draws the `n` images `asked` asks of `prompt`, or edits the
    /// references it gives, after refusing what Muse Image does not take.
    async fn generated(
        &self,
        prompt: &str,
        asked: GenerateWithOptionsOptions,
    ) -> Result<Vec<ImageResult>, ImageError> {
        let GenerateWithOptionsOptions {
            size,
            n,
            reference_images,
            options,
            mask,
            on_progress,
        } = asked;
        if mask.is_some() {
            return Err(ImageRequestError::new("Muse Image does not take a mask").into());
        }
        if on_progress.is_some() {
            let said = "MetaImageProvider does not stream previews";
            return Err(ImageRequestError::new(said).into());
        }
        let options = options.unwrap_or_default();
        self.refuse(&options, n, reference_images.len())?;
        let body = body_of(&self.config, prompt, size.as_deref(), n, &options)?;
        let edit = !reference_images.is_empty();
        let body = if edit {
            edited(body, &reference_images)?
        } else {
            generation_of(&body)
        };
        // A JSON value always writes.
        let body = serde_json::to_vec(&Value::Object(body)).unwrap_or_default();
        let url = if edit { &self.edits } else { &self.generations };
        let answer = self.answered(url, &body).await?;
        Ok(results_of(&answer, n)?)
    }

    /// Refuses, before the billable call, what the catalogue says the model
    /// does not take; for a model it does not know, any control, its
    /// capabilities being unknown (RFC §25.6); then a count under one.
    fn refuse(
        &self,
        options: &ImageOptions,
        n: u32,
        references: usize,
    ) -> Result<(), ImageRequestError> {
        let entry = self.catalog_entry();
        if let Some(image) = entry.as_ref().and_then(ImageCatalogEntry::image) {
            image.validate_request(options, None, n, references, false)?;
        } else if !options.supplied().is_empty() {
            return Err(ImageRequestError::new(
                "Advanced controls require a model with known image capabilities",
            ));
        }
        if n < 1 {
            return Err(ImageRequestError::new(format!(
                "n must be at least 1, got {n}"
            )));
        }
        Ok(())
    }
}

/// The headers every request carries: the key as a bearer, unless the
/// base URL holds user information, which the client sends in its place. An
/// empty key sends none: Python's openai SDK builds no client without one,
/// and the provider is built, as the chat providers are.
fn headers_of(config: &MetaImageConfig, url: &reqwest::Url) -> Result<HeaderMap, Failure> {
    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    if !config.api_key.is_empty() && !has_user_information(url) {
        let bearer = HeaderValue::from_str(&format!("Bearer {}", config.api_key));
        let mut bearer = bearer.map_err(|_| Failure::unbuilt("its key cannot go in a header"))?;
        bearer.set_sensitive(true);
        headers.insert(AUTHORIZATION, bearer);
    }
    Ok(headers)
}

/// A failure of the provider's own, in its words: final.
fn own_failure(message: String) -> ProviderError {
    let options = ProviderErrorOptions {
        provider: PROVIDER.to_owned(),
        ..ProviderErrorOptions::default()
    };
    ProviderError::new(message, options)
}

/// The word an option's value is written as on the wire.
fn word_of(value: &impl Serialize) -> Option<String> {
    match serde_json::to_value(value) {
        Ok(Value::String(word)) => Some(word),
        Ok(_) | Err(_) => None,
    }
}

/// The request's members, as Python's `_build_body` writes them, in its
/// order: the count, bytes asked in place of a URL, the tools the
/// generator may use, the configured ones and the searches the call asks,
/// the size, then the reasoning strength, the moderation and the format,
/// the call's over the configuration's.
fn body_of(
    config: &MetaImageConfig,
    prompt: &str,
    size: Option<&str>,
    n: u32,
    options: &ImageOptions,
) -> Result<Map<String, Value>, ImageRequestError> {
    let searched = options.search_types.iter().flatten().filter_map(word_of);
    let tools: Vec<String> = config.tools.iter().cloned().chain(searched).collect();
    let uses = |tool: &str| tools.iter().any(|named| named == tool);
    let mut body = Map::new();
    body.insert("model".to_owned(), config.model.clone().into());
    body.insert("prompt".to_owned(), prompt.into());
    body.insert("n".to_owned(), n.into());
    body.insert("response_format".to_owned(), "b64_json".into());
    let enabled = json!({
        "enable_web_search": uses("web_search"),
        "enable_image_search": uses("image_search"),
        "enable_shell": uses("shell"),
    });
    if config.model == IMAGE_2 {
        if !tools.is_empty() || config.reasoning_strength.is_some() || config.moderation.is_some() {
            return Err(ImageRequestError::new(
                "Muse Image 2.0 does not accept tools, reasoning_strength or moderation",
            ));
        }
    } else {
        body.insert("tool_enablement".to_owned(), enabled);
    }
    if let Some(id) = &config.safety_identifier {
        if id.trim().is_empty() || id.chars().count() > 64 {
            return Err(ImageRequestError::new(
                "safety_identifier must contain 1 to 64 characters",
            ));
        }
        body.insert("safety_identifier".into(), id.as_str().into());
    }
    if let Some(size) = size {
        body.insert(
            "size".to_owned(),
            size_of(size, config.model == IMAGE_2)?.into(),
        );
    }
    let reasoning = match options.thinking_level {
        Some(level) => Some(reasoning_of(level)?),
        None => config.reasoning_strength.clone(),
    };
    let moderation = options.moderation.as_ref().and_then(word_of);
    let output_format = options.output_format.as_ref().and_then(word_of);
    let controls = [
        ("reasoning_strength", reasoning),
        (
            "moderation",
            moderation.or_else(|| config.moderation.clone()),
        ),
        (
            "output_format",
            output_format.or_else(|| config.output_format.clone()),
        ),
    ];
    for (name, value) in controls {
        if let Some(value) = value {
            body.insert(name.to_owned(), value.into());
        }
    }
    Ok(body)
}

/// The reasoning strength a thinking level asks: `minimal` is `low`.
fn reasoning_of(level: ImageThinkingLevel) -> Result<String, ImageRequestError> {
    match level {
        ImageThinkingLevel::Minimal => Ok("low".to_owned()),
        ImageThinkingLevel::High => Ok("high".to_owned()),
        // The catalogue refuses it first: Muse Image takes no other.
        ImageThinkingLevel::Medium => Err(ImageRequestError::new(
            "thinking_level must be one of minimal, high",
        )),
    }
}

/// `size` as Meta reads it (Python's `_size`): `auto`, or two positive
/// sides, which set the ratio.
fn size_of(size: &str, exact: bool) -> Result<String, ImageRequestError> {
    if size.trim().eq_ignore_ascii_case("auto") {
        return Ok("auto".to_owned());
    }
    let (width, height) = parse_size(size)?;
    if exact {
        // Round only for validation. Meta returns the original dimensions.
        let (w, h) = (u64::from(width), u64::from(height));
        let pixels = w.div_ceil(16) * h.div_ceil(16);
        if w > 4 * h || h > 4 * w || !(1024..=18000).contains(&pixels) {
            return Err(ImageRequestError::new(
                "Muse Image 2.0 requires a ratio from 1:4 to 4:1 and 262144 to 4608000 pixels with sides rounded up to 16",
            ));
        }
    }
    Ok(format!("{width}x{height}"))
}

/// An edit's body: the members as built, the references after them as
/// `images`, each `{"image_url": ...}`.
fn edited(
    mut body: Map<String, Value>,
    references: &[AiImagePart],
) -> Result<Map<String, Value>, ImageRequestError> {
    let references: Vec<Value> = references
        .iter()
        .enumerate()
        .map(|(at, part)| reference_of(part, at))
        .collect::<Result<_, _>>()?;
    body.insert("images".to_owned(), references.into());
    Ok(body)
}

/// A generation's body as the SDK writes it: the members it takes in its
/// order, then Meta's own, its extra body, as they were built.
fn generation_of(body: &Map<String, Value>) -> Map<String, Value> {
    let known = SDK_ORDER
        .iter()
        .filter_map(|name| Some(((*name).to_owned(), body.get(*name)?.clone())));
    let extra = body
        .iter()
        .filter(|(name, _)| !SDK_ORDER.contains(&name.as_str()))
        .map(|(name, value)| (name.clone(), value.clone()));
    known.chain(extra).collect()
}

/// A reference image as an edit takes it: a remote URL as it is, for Meta to
/// fetch; inline bytes decoded, which proves them, and written again as a
/// canonical data URI (Python's `_reference`).
fn reference_of(part: &AiImagePart, at: usize) -> Result<Value, ImageRequestError> {
    if let Some(id) = part.url.strip_prefix("meta-file://") {
        if id.is_empty()
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(ImageRequestError::new(format!(
                "invalid Meta file identifier at reference {at}"
            )));
        }
        return Ok(json!({"file_id": id}));
    }
    if !part.url.starts_with("data:") {
        return Ok(json!({ "image_url": part.url }));
    }
    let options = ParseDataUriOptions {
        fallback_mime: part.mime_type.clone(),
    };
    let (mime_type, data) = parse_data_uri(&part.url, options)
        .map_err(|unread| ImageRequestError::new(format!("reference image {at}: {unread}")))?;
    Ok(json!({ "image_url": to_data_uri(&data, &mime_type) }))
}

/// The `expected` images of an answer (Python's `_results`), each typed by
/// its bytes, Meta declaring none, WebP when they show nothing; the call's
/// usage on the first alone.
fn results_of(answer: &Value, expected: u32) -> Result<Vec<ImageResult>, ProviderError> {
    let images = answer.get("data").and_then(Value::as_array);
    let images = images.map(Vec::as_slice).unwrap_or_default();
    if usize::try_from(expected).ok() != Some(images.len()) {
        let count = images.len();
        let said = format!("Meta returned {count} image(s) for a request of {expected}");
        return Err(own_failure(said));
    }
    let usage = usage_of(answer.get("usage"));
    let mut results = Vec::with_capacity(images.len());
    for (at, image) in images.iter().enumerate() {
        let payload = image.get("b64_json").and_then(Value::as_str);
        let Some(data) = payload.filter(|data| !data.is_empty()) else {
            return Err(own_failure(format!(
                "Meta returned image {at} without inline bytes despite the request naming \
                 b64_json (RFC §25.3)"
            )));
        };
        let typed = PayloadMimeTypeOptions {
            fallback: "image/webp".to_owned(),
        };
        let mime_type = payload_mime_type(None, data, typed);
        let uri = format!("data:{mime_type};base64,{data}");
        let mut result =
            ImageResult::new(uri, mime_type).map_err(|refused| own_failure(refused.to_string()))?;
        result.revised_prompt = image
            .get("revised_prompt")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if at == 0 {
            result.usage.clone_from(&usage);
        }
        results.push(result);
    }
    Ok(results)
}

/// Meta's usage as the counters RFC §25.5 names (Python's `_usage`): the
/// input's text and image shares where it splits them, else its whole as
/// the text input; the output as the image's.
fn usage_of(usage: Option<&Value>) -> Metadata {
    let mut counters = Metadata::new();
    let Some(Value::Object(usage)) = usage else {
        return counters;
    };
    let details = usage.get("input_tokens_details");
    let share = |name: &str| {
        let share = details.and_then(|details| details.get(name));
        share.and_then(common::count_of)
    };
    let input = usage.get("input_tokens").and_then(common::count_of);
    match (share("text_tokens"), share("image_tokens")) {
        (Some(text), images) => {
            counters.insert("input_tokens".to_owned(), text.into());
            if let Some(images) = images {
                counters.insert("input_image_tokens".to_owned(), images.into());
            }
        }
        (None, _) => {
            if let Some(input) = input {
                counters.insert("input_tokens".to_owned(), input.into());
            }
        }
    }
    if let Some(output) = usage.get("output_tokens").and_then(common::count_of) {
        counters.insert("output_image_tokens".to_owned(), output.into());
    }
    counters
}

impl ImageProvider for MetaImage {
    fn name(&self) -> &'static str {
        "MetaImageProvider"
    }

    fn model_name(&self) -> &str {
        &self.config.model
    }

    fn supports_editing(&self) -> bool {
        true
    }

    fn available_models() -> Vec<ImageCatalogEntry> {
        CATALOGUE.clone()
    }

    fn generate<'a>(
        &'a self,
        prompt: &'a str,
        options: GenerateOptions,
    ) -> impl Future<Output = Result<Vec<ImageResult>, ImageError>> + Send + 'a {
        let GenerateOptions {
            size,
            n,
            reference_images,
        } = options;
        let asked = GenerateWithOptionsOptions {
            size,
            n,
            reference_images,
            ..GenerateWithOptionsOptions::default()
        };
        async move { self.generated(prompt, asked).await }
    }

    #[expect(
        clippy::manual_async_fn,
        reason = "the trait's future, of the prompt's and the provider's lifetime"
    )]
    fn generate_with_options<'a>(
        &'a self,
        prompt: &'a str,
        options: GenerateWithOptionsOptions,
    ) -> impl Future<Output = Result<Vec<ImageResult>, ImageError>> + Send + 'a {
        async move { self.generated(prompt, options).await }
    }
}

#[cfg(test)]
mod replay;
#[cfg(test)]
mod tests;

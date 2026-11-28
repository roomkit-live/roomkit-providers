//! xAI's image provider (RFC §25): Python's `XAIImageProvider`, on xAI's
//! images API, a generation (`POST /v1/images/generations`) or an edit
//! (`POST /v1/images/edits`), both JSON, on the shared client.
//!
//! One request draws the `n` images asked. A size is sent as xAI names a
//! geometry, an aspect ratio and a resolution tier, never rounded to a
//! neighbour. The images come back as bytes, never as an expiring URL. A
//! paid generation is never tried again on its own.

mod config;

use std::sync::{Arc, LazyLock};

use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use roomkit::model::Metadata;
use roomkit_ai::image::{
    GenerateOptions, ImageCatalogEntry, ImageError, ImageProvider, ImageRequestError, ImageResult,
    PAID_GENERATION_RETRYABLE, ParseDataUriOptions, PayloadMimeTypeOptions, parse_data_uri,
    parse_size, payload_mime_type, to_data_uri,
};
use roomkit_ai::{AiImagePart, ProviderError, ProviderErrorOptions};
use roomkit_core::rules::python_repr;
use roomkit_providers_client::endpoint::{has_user_information, joined};
use roomkit_providers_client::failure::{MESSAGE_LIMIT, own, told};
use roomkit_providers_client::retry::{Past, Rule};
use roomkit_providers_client::{Call, Client, Exit, Failure, Settings, Timeouts, tried_again};
use serde_json::{Map, Value, json};

pub use self::config::XaiImageConfig;

/// The name of the provider's failures.
const PROVIDER: &str = "xai";

/// The most bytes of an answer read: ten images of the largest tier, as
/// base64.
const ANSWER_LIMIT: usize = 512 * 1024 * 1024;

/// No answer is waited for again: the provider makes one try.
const RETRY: Rule = Rule {
    longest_asked: 0.0,
    past_it: Past::Final,
};

/// The aspect ratios xAI's images API takes. A size of another ratio is
/// refused, never rounded: a geometry silently changed is a failure the
/// caller can neither see nor correct (RFC §25.2).
const ASPECT_RATIOS: [&str; 13] = [
    "1:1", "16:9", "9:16", "4:3", "3:4", "3:2", "2:3", "2:1", "1:2", "20:9", "9:20", "19.5:9",
    "9:19.5",
];

/// The two ratios xAI spells with a fraction, by the name their reduced
/// pixels give: 1300x600 reduces to 13:6, which is 19.5:9.
const RATIO_ALIASES: [(&str, &str); 2] = [("13:6", "19.5:9"), ("6:13", "9:19.5")];

/// The resolution tiers, by the largest side each covers: a size asks the
/// smallest that covers its largest side.
const SIZE_TIERS: [(u32, &str); 2] = [(1024, "1k"), (2048, "2k")];

/// The catalogue of xAI's image models, Python's (`catalog/xai_images.json`,
/// written by `scripts/generate_openai_catalogue.py`).
static CATALOGUE: LazyLock<Vec<ImageCatalogEntry>> = LazyLock::new(|| {
    let written: Value =
        serde_json::from_str(include_str!("../../../catalog/xai_images.json")).unwrap_or_default();
    let models = written.get("models").cloned().unwrap_or_default();
    serde_json::from_value(models).unwrap_or_default()
});

/// xAI's image provider: Python's `XAIImageProvider`. A request with
/// reference images is an edit, which xAI serves at another endpoint: the
/// provider absorbs it (RFC §25.4).
#[derive(Clone)]
pub struct XaiImage {
    config: Arc<XaiImageConfig>,
    generations: reqwest::Url,
    edits: reqwest::Url,
    headers: HeaderMap,
    client: Client,
    exit: Arc<Exit>,
}

impl std::fmt::Debug for XaiImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("XaiImage")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl XaiImage {
    /// The provider for `config`.
    ///
    /// # Errors
    ///
    /// A failure before any request: a base URL that is no `http` or
    /// `https` URL, a key that can go in no header, or a client that could
    /// not be built.
    pub fn new(config: XaiImageConfig) -> Result<Self, ProviderError> {
        Self::built(config).map_err(|failure| Exit::unbuilt(PROVIDER, &failure))
    }

    fn built(config: XaiImageConfig) -> Result<Self, Failure> {
        let generations = joined(&config.base_url, "/images/generations")?;
        let edits = joined(&config.base_url, "/images/edits")?;
        let headers = headers_of(&config, &generations)?;
        let settings = Settings {
            timeouts: Timeouts::new(config.timeout, config.connect_timeout)?,
            max_retries: 0,
            retry: RETRY,
            refused,
            tried_again: tried_again!("roomkit::providers::xai"),
        };
        let mut client = Client::new(settings)?;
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
            .map_err(|failure| self.failed(&failure))?;
        serde_json::from_slice(&answer)
            .map_err(|error| self.exit.leave(&Failure::malformed(&error)))
    }

    /// The client's `failure` as the provider's: a request lost in transport
    /// is tried again only where it never left, the vendor having run
    /// nothing (Python's `never_sent`).
    fn failed(&self, failure: &Failure) -> ProviderError {
        let mut error = self.exit.leave(failure);
        if let Some(transport) = failure.transport_of() {
            error.retryable = transport.unsent;
        }
        error
    }

    /// Generates the `n` images `options` asks of `prompt`: an edit of the
    /// references it gives.
    async fn generated(
        &self,
        prompt: &str,
        options: GenerateOptions,
    ) -> Result<Vec<ImageResult>, ImageError> {
        let GenerateOptions {
            size,
            n,
            reference_images,
        } = options;
        if n < 1 {
            let said = format!("n must be at least 1, got {n}");
            return Err(ImageRequestError::new(said).into());
        }
        let edit = !reference_images.is_empty();
        if edit && !self.supports_editing() {
            let said = format!(
                "model {} does not take reference images; an edit silently redrawn from the \
                 prompt alone would drop them (RFC §25.4)",
                python_repr(&self.config.model)
            );
            return Err(ImageRequestError::new(said).into());
        }
        let body = body_of(&self.config, prompt, size.as_deref(), n, &reference_images)?;
        // A JSON value always writes.
        let body = serde_json::to_vec(&body).unwrap_or_default();
        let url = if edit { &self.edits } else { &self.generations };
        let answer = self.answered(url, &body).await?;
        Ok(results_of(&answer, n)?)
    }
}

/// The headers every request carries: the key as a bearer, unless the
/// base URL holds user information, which the client sends in its place. An
/// empty key sends none: Python's openai SDK builds no client without one,
/// and the provider is built, as the chat providers are.
fn headers_of(config: &XaiImageConfig, url: &reqwest::Url) -> Result<HeaderMap, Failure> {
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

/// The failure of a request xAI refused: its status and what it answered,
/// the body written after `Error code: <status> - ` when it is JSON, else
/// the text alone, as Python's `status_error_text` words it. Tried again
/// only where the vendor ran nothing (`PAID_GENERATION_RETRYABLE`).
fn refused(status: u16, body: &[u8]) -> Failure {
    let answered = String::from_utf8_lossy(body);
    let text = answered.trim();
    let said = if text.is_empty() {
        vec![own(format!("Error code: {status}"))]
    } else if serde_json::from_str::<Value>(text).is_ok() {
        vec![
            own(format!("Error code: {status} - ")),
            told(text.to_owned(), MESSAGE_LIMIT),
        ]
    } else {
        vec![told(text.to_owned(), MESSAGE_LIMIT)]
    };
    let retryable = PAID_GENERATION_RETRYABLE.contains(&status);
    Failure::said(said, retryable, Some(status))
}

/// A failure of the provider's own, in its words: final.
fn own_failure(message: String) -> ProviderError {
    let options = ProviderErrorOptions {
        provider: PROVIDER.to_owned(),
        ..ProviderErrorOptions::default()
    };
    ProviderError::new(message, options)
}

/// The body of the request, as Python's `_build_body` writes it: the count,
/// bytes asked in place of a URL, the size as a ratio and a tier, which win
/// over the configured tier, the configuration's quality, then the
/// references, `image` for one, `images` for several. An edit is sent as it
/// is built; a generation as the SDK writes it, the quality before the
/// bytes asked.
fn body_of(
    config: &XaiImageConfig,
    prompt: &str,
    size: Option<&str>,
    n: u32,
    references: &[AiImagePart],
) -> Result<Value, ImageRequestError> {
    let edit = !references.is_empty();
    let mut body = Map::new();
    body.insert("model".to_owned(), config.model.clone().into());
    body.insert("prompt".to_owned(), prompt.into());
    body.insert("n".to_owned(), n.into());
    if edit {
        body.insert("response_format".to_owned(), "b64_json".into());
    }
    if let Some(size) = size {
        let (aspect_ratio, tier) = geometry(size)?;
        body.insert("aspect_ratio".to_owned(), aspect_ratio.into());
        body.insert("resolution".to_owned(), tier.into());
    } else if let Some(resolution) = &config.resolution {
        body.insert("resolution".to_owned(), resolution.clone().into());
    }
    if let Some(quality) = &config.quality {
        body.insert("quality".to_owned(), quality.clone().into());
    }
    if !edit {
        body.insert("response_format".to_owned(), "b64_json".into());
    }
    let mut references: Vec<Value> = references
        .iter()
        .enumerate()
        .map(|(at, part)| reference_of(part, at))
        .collect::<Result<_, _>>()?;
    match references.len() {
        0 => {}
        1 => {
            body.insert("image".to_owned(), references.remove(0));
        }
        _ => {
            body.insert("images".to_owned(), references.into());
        }
    }
    Ok(Value::Object(body))
}

/// `size` as xAI names a geometry (Python's `_geometry`): its pixels
/// reduced to a ratio xAI offers, and the smallest tier that covers its
/// largest side.
fn geometry(size: &str) -> Result<(String, &'static str), ImageRequestError> {
    let (width, height) = parse_size(size)?;
    let divisor = gcd(width, height);
    let reduced = format!("{}:{}", width / divisor, height / divisor);
    let alias = RATIO_ALIASES
        .iter()
        .find(|(spelled, _)| *spelled == reduced);
    let aspect_ratio = alias.map_or(reduced, |(_, named)| (*named).to_owned());
    if !ASPECT_RATIOS.contains(&aspect_ratio.as_str()) {
        let mut offered = ASPECT_RATIOS;
        offered.sort_unstable();
        let said = format!(
            "size {} reduces to aspect ratio {aspect_ratio}, which xAI does not offer; \
             supported ratios are {}",
            python_repr(size),
            offered.join(", ")
        );
        return Err(ImageRequestError::new(said));
    }
    let largest = width.max(height);
    let tier = SIZE_TIERS.iter().find(|(ceiling, _)| largest <= *ceiling);
    let Some((_, tier)) = tier else {
        let said = format!("size {} exceeds xAI's largest tier (2k)", python_repr(size));
        return Err(ImageRequestError::new(said));
    };
    Ok((aspect_ratio, tier))
}

/// The greatest common divisor of two sides, neither zero.
const fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// A reference image as an edit takes it: a remote URL as it is, for xAI to
/// fetch; inline bytes decoded, which proves them, and written again as a
/// canonical data URI (Python's `_reference`).
fn reference_of(part: &AiImagePart, at: usize) -> Result<Value, ImageRequestError> {
    if !part.url.starts_with("data:") {
        return Ok(json!({ "url": part.url, "type": "image_url" }));
    }
    let options = ParseDataUriOptions {
        fallback_mime: part.mime_type.clone(),
    };
    let (mime_type, data) = parse_data_uri(&part.url, options)
        .map_err(|unread| ImageRequestError::new(format!("reference image {at}: {unread}")))?;
    let url = to_data_uri(&data, &mime_type);
    Ok(json!({ "url": url, "type": "image_url" }))
}

/// The `expected` images of an answer (Python's `_results`), the call's
/// usage on the first alone: split across the images, it would make up
/// numbers xAI never reported.
fn results_of(answer: &Value, expected: u32) -> Result<Vec<ImageResult>, ProviderError> {
    let images = answer.get("data").and_then(Value::as_array);
    let images = images.map(Vec::as_slice).unwrap_or_default();
    if usize::try_from(expected).ok() != Some(images.len()) {
        let count = images.len();
        let said = format!("xAI returned {count} image(s) for a request of {expected}");
        return Err(own_failure(said));
    }
    let usage = usage_of(answer.get("usage"));
    let mut results = Vec::with_capacity(images.len());
    for (at, image) in images.iter().enumerate() {
        let payload = image.get("b64_json").and_then(Value::as_str);
        let Some(data) = payload.filter(|data| !data.is_empty()) else {
            return Err(own_failure(format!(
                "xAI returned image {at} without inline bytes despite the request naming \
                 b64_json; an expiring URL is not a result roomkit returns (RFC §25.3)"
            )));
        };
        // The media type it declares, else the one its bytes show: xAI
        // draws JPEG unless told otherwise.
        let declared = image.get("mime_type").and_then(Value::as_str);
        let mime_type = payload_mime_type(declared, data, PayloadMimeTypeOptions::default());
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

/// xAI's usage as the counters RFC §25.5 names (Python's `_usage`): its
/// input as the text input, xAI breaking down no reference's share, and its
/// output as the image's, the endpoint writing no text.
fn usage_of(usage: Option<&Value>) -> Metadata {
    let mut counters = Metadata::new();
    let Some(Value::Object(usage)) = usage else {
        return counters;
    };
    let whole = |value: &Value| value.as_i64().or_else(|| value.as_f64().map(f64_whole));
    let counted = [
        ("input_tokens", "input_tokens"),
        ("output_tokens", "output_image_tokens"),
    ];
    for (said, counter) in counted {
        if let Some(count) = usage.get(said).and_then(whole) {
            counters.insert(counter.to_owned(), count.into());
        }
    }
    counters
}

/// A count written as a fraction, whole as Python's `int` makes it.
#[expect(
    clippy::cast_possible_truncation,
    reason = "Python's int() of a float truncates; a count past 64 bits saturates"
)]
fn f64_whole(value: f64) -> i64 {
    value.trunc() as i64
}

/// Whether the catalogue's `entry` takes reference images: its `edit` tag.
fn edits(entry: &ImageCatalogEntry) -> bool {
    let capabilities = match entry {
        ImageCatalogEntry::Image(entry) => &entry.capabilities,
        ImageCatalogEntry::Model(entry) => &entry.capabilities,
    };
    capabilities.iter().any(|capability| capability == "edit")
}

impl ImageProvider for XaiImage {
    fn name(&self) -> &'static str {
        "XAIImageProvider"
    }

    fn model_name(&self) -> &str {
        &self.config.model
    }

    /// Whether the configured model takes reference images, by the
    /// catalogue's `edit` tag: a model it does not know, newer than it, is
    /// taken to.
    fn supports_editing(&self) -> bool {
        let known = CATALOGUE
            .iter()
            .find(|entry| entry.id() == self.config.model);
        known.is_none_or(edits)
    }

    fn available_models() -> Vec<ImageCatalogEntry> {
        CATALOGUE.clone()
    }

    #[expect(
        clippy::manual_async_fn,
        reason = "the trait's future, of the prompt's and the provider's lifetime"
    )]
    fn generate<'a>(
        &'a self,
        prompt: &'a str,
        options: GenerateOptions,
    ) -> impl Future<Output = Result<Vec<ImageResult>, ImageError>> + Send + 'a {
        async move { self.generated(prompt, options).await }
    }
}

#[cfg(test)]
mod replay;
#[cfg(test)]
mod tests;

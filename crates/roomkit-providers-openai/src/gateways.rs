//! Chat Completions shared by Vercel AI Gateway and Amazon Bedrock Runtime.
//! The host supplies a bearer key or a source of renewable bearer tokens.

use roomkit_ai::ProviderError;
use roomkit_providers_client::Exit;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value, json};

use crate::failure::Failure;
use crate::vendor::{Vendor, vendor_provider};
use crate::{OpenAi, OpenAiApi, OpenAiConfig};

pub(crate) const VERCEL_URL: &str = "https://ai-gateway.vercel.sh/v1";

/// Amazon recommends at least 8192 completion tokens for Ergo, including reasoning.
fn chat(api_key: String, model: String) -> OpenAiConfig {
    let mut config = OpenAiConfig::new(api_key, model);
    if matches!(
        config.model.as_str(),
        "amazon/ergo-1.0" | "global.amazon.ergo-1.0" | "us.amazon.ergo-1.0"
    ) {
        config.max_tokens = Some(8192);
        config.use_max_completion_tokens = Some(true);
        config.supports_custom_temperature = Some(false);
    }
    config
}

// Python sends the shared fields beside each gateway's options. Keep an
// explicit null token limit distinct from an omitted one.
fn read_chat<'de, D: Deserializer<'de>>(deserializer: D) -> Result<OpenAiConfig, D::Error> {
    let mut fields = Map::deserialize(deserializer)?;
    if let Some(model) = fields.get("model").and_then(Value::as_str) {
        let defaults = chat(String::new(), model.to_owned());
        fields
            .entry("max_tokens")
            .or_insert_with(|| defaults.max_tokens.into());
        fields
            .entry("use_max_completion_tokens")
            .or_insert_with(|| defaults.takes_max_completion_tokens().into());
        fields
            .entry("supports_custom_temperature")
            .or_insert_with(|| defaults.takes_temperature().into());
    }
    serde_json::from_value(Value::Object(fields)).map_err(serde::de::Error::custom)
}

fn invalid(vendor: Vendor, reason: &'static str) -> ProviderError {
    Exit::unbuilt(vendor.provider(), &Failure::unbuilt(reason))
}

fn build(chat: OpenAiConfig, vendor: Vendor) -> Result<OpenAi, ProviderError> {
    if chat.api != OpenAiApi::ChatCompletions {
        return Err(invalid(vendor, "this provider uses Chat Completions"));
    }
    if chat.model.trim().is_empty() {
        return Err(invalid(vendor, "a model ID is required"));
    }
    if chat.api_key.trim().is_empty() && chat.token_source.is_none() {
        return Err(invalid(
            vendor,
            "a bearer key or a token source is required",
        ));
    }
    OpenAi::for_vendor(chat, vendor)
}

/// Vercel AI Gateway credentials, model and optional routing controls.
/// The JSON form flattens the fields of [`OpenAiConfig`] beside `only` and `order`.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct VercelConfig {
    /// Chat settings. A custom base URL can point to a proxy.
    #[serde(flatten, deserialize_with = "read_chat")]
    pub chat: OpenAiConfig,
    /// Restrict routing to these providers, including on retries.
    pub only: Option<Vec<String>>,
    /// Prefer these providers in order, without excluding others.
    pub order: Option<Vec<String>>,
}

impl VercelConfig {
    const VENDOR: Vendor = Vendor::Vercel;

    /// Use the gateway key and a model ID such as `amazon/ergo-1.0`.
    pub fn new(api_key: impl Into<String>, model: impl Into<String>) -> Self {
        let mut chat = chat(api_key.into(), model.into());
        chat.base_url = Some(VERCEL_URL.to_owned());
        Self {
            chat,
            only: None,
            order: None,
        }
    }

    fn provider(mut self) -> Result<OpenAi, ProviderError> {
        self.chat
            .base_url
            .get_or_insert_with(|| VERCEL_URL.to_owned());
        if self.only.is_some() || self.order.is_some() {
            let body = self.chat.extra_body.get_or_insert_default();
            let routing = gateway_options(body)?;
            set_route(routing, "only", self.only)?;
            set_route(routing, "order", self.order)?;
        }
        build(self.chat, Self::VENDOR)
    }
}

fn set_route(
    routing: &mut Map<String, Value>,
    name: &str,
    providers: Option<Vec<String>>,
) -> Result<(), ProviderError> {
    let Some(providers) = providers else {
        return Ok(());
    };
    if providers.is_empty() || providers.iter().any(|s| s.trim().is_empty()) {
        return Err(invalid(
            Vendor::Vercel,
            "routing requires a nonempty list of provider IDs",
        ));
    }
    if routing.contains_key(name) {
        return Err(invalid(
            Vendor::Vercel,
            "duplicate routing option in providerOptions.gateway",
        ));
    }
    routing.insert(name.to_owned(), providers.into());
    Ok(())
}

fn gateway_options(
    body: &mut Map<String, Value>,
) -> Result<&mut Map<String, Value>, ProviderError> {
    let options = body.entry("providerOptions").or_insert_with(|| json!({}));
    let gateway = options
        .as_object_mut()
        .ok_or_else(|| invalid(Vendor::Vercel, "providerOptions must be an object"))?
        .entry("gateway")
        .or_insert_with(|| json!({}));
    gateway
        .as_object_mut()
        .ok_or_else(|| invalid(Vendor::Vercel, "providerOptions.gateway must be an object"))
}

vendor_provider!(
    /// Vercel AI Gateway with optional provider restrictions and live model discovery.
    Vercel, VercelConfig, built by its configuration
);

/// Amazon Bedrock Runtime with a Bedrock API key or a renewable bearer token.
/// Supply an inference profile ID when the model requires one.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct BedrockConfig {
    /// Chat settings. A base URL overrides the regional endpoint.
    #[serde(flatten, deserialize_with = "read_chat")]
    pub chat: OpenAiConfig,
    /// Source AWS region, e.g. `us-west-2`. Required to build the provider.
    #[serde(default)]
    pub region: String,
}

impl BedrockConfig {
    const VENDOR: Vendor = Vendor::Bedrock;

    /// Use Bedrock's regional Runtime API with a model or inference profile ID.
    pub fn new(
        api_key: impl Into<String>,
        region: impl Into<String>,
        model: impl Into<String>,
    ) -> Self {
        Self {
            chat: chat(api_key.into(), model.into()),
            region: region.into(),
        }
    }

    fn provider(mut self) -> Result<OpenAi, ProviderError> {
        let region = &self.region;
        if region.is_empty()
            || region.len() > 63
            || region.starts_with('-')
            || region.ends_with('-')
            || !region
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(invalid(Self::VENDOR, "invalid Bedrock region"));
        }
        if self.chat.model == "amazon.ergo-1.0" {
            return Err(invalid(
                Self::VENDOR,
                "Ergo requires global.amazon.ergo-1.0 or us.amazon.ergo-1.0",
            ));
        }
        self.chat.base_url.get_or_insert_with(|| {
            let domain = if region.starts_with("cn-") {
                "amazonaws.com.cn"
            } else {
                "amazonaws.com"
            };
            format!("https://bedrock-runtime.{region}.{domain}/openai/v1")
        });
        build(self.chat, Self::VENDOR)
    }
}

vendor_provider!(
    /// Amazon Bedrock Runtime via its OpenAI-compatible Chat Completions API.
    Bedrock, BedrockConfig, built by its configuration
);

#[cfg(test)]
mod tests;

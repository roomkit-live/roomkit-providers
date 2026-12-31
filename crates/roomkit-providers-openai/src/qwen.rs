//! Qwen: Python's `roomkit.providers.qwen`, its provider over Qwen's
//! OpenAI-compatible Chat Completions API, and its configuration.

use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use roomkit::model::Metadata;

use crate::vendor::{Vendor, into_openai, vendor_config_form, vendor_provider};

/// Qwen's endpoint and how it is called: Python's `QwenConfig`, its fields
/// `OpenAIConfig`'s and `enable_thinking`, built with [`QwenConfig::new`] and
/// struct update.
///
/// Its `Debug` never prints the API key, nor the base URL's user
/// information, path or query, which may carry credentials.
#[derive(Clone)]
pub struct QwenConfig {
    /// The key a request carries as its bearer token; empty sends none.
    pub api_key: String,
    /// Qwen's endpoint; another URL points at a proxy or a server of your
    /// own.
    pub base_url: String,
    /// The model asked.
    pub model: String,
    /// The token bound; `None` sends none. From Qwen 4 on it holds the
    /// reasoning too, and those models reason by default: a small bound cuts
    /// the answer short, so [`QwenConfig::new`] sets none for them.
    pub max_tokens: Option<u32>,
    /// The longest wait between two reads of an answer.
    pub timeout: Duration,
    /// The longest wait for a connection.
    pub connect_timeout: Duration,
    /// How many times a failed request is tried again.
    pub max_retries: u32,
    /// Whether a streamed answer asks for its usage
    /// (`stream_options.include_usage`).
    pub include_stream_usage: bool,
    /// Whether the bound goes as `max_completion_tokens` rather than `max_tokens`.
    pub use_max_completion_tokens: bool,
    /// Whether the turn's temperature is sent.
    pub supports_custom_temperature: bool,
    /// The reasoning depth; the turn's own outranks it.
    pub reasoning_effort: Option<String>,
    /// Refused when set, as Python's config refuses it: the provider applies
    /// its vendor's own rule on a turn with tools (RFC §6.7).
    pub supports_reasoning_effort_with_tools: Option<bool>,
    /// A server of your own may read a round's reasoning in a field this names;
    /// the provider sends none back unless it names one.
    pub thinking_field: Option<String>,
    /// Whether the server honours a `json_schema` response format (RFC
    /// §6.7, Python's `supports_response_schema`): `None` leaves it to the
    /// provider's default.
    pub supports_response_schema: Option<bool>,
    /// Whether the server takes a `json_schema` response format beside
    /// function tools (RFC §6.7): `None` leaves it to the provider.
    pub supports_response_schema_with_tools: Option<bool>,
    /// The headers every request carries beside the bearer token.
    pub default_headers: Option<BTreeMap<String, String>>,
    /// Members merged into every request's body, the turn's own winning.
    pub extra_body: Option<Metadata>,
    /// Qwen's thinking mode forced on or off for every turn; `None` leaves the
    /// model's default. The turn's switch outranks it (RFC §6.7).
    pub enable_thinking: Option<bool>,
}

impl QwenConfig {
    /// Whether the configuration takes a thinking field: it sends no reasoning
    /// back unless it names a field.
    pub(crate) const TAKES_THINKING_FIELD: bool = true;
    /// Whether the configuration takes the setting of a turn with tools:
    /// the vendor's own rule decides it.
    pub(crate) const TAKES_TOOL_TURN_SETTING: bool = false;
    /// Whether the configuration refuses a key that is not ASCII: the provider
    /// refuses one when it is built.
    pub(crate) const ASCII_KEY: bool = false;
    /// The model a form that names none asks: none, one is required.
    pub(crate) const MODEL: Option<&'static str> = None;
    /// The vendor whose rules the provider applies.
    pub(crate) const VENDOR: Vendor = Vendor::Qwen {
        enable_thinking: None,
    };

    /// The configuration calling Qwen's own endpoint with `api_key` for
    /// `model`, with Python's defaults.
    pub fn new(api_key: impl Into<String>, model: impl Into<String>) -> Self {
        let model = model.into();
        Self {
            api_key: api_key.into(),
            base_url: "https://dashscope-intl.aliyuncs.com/compatible-mode/v1".to_owned(),
            max_tokens: (!bounds_reasoning(&model)).then_some(1024),
            model,
            timeout: Duration::from_secs(30),
            connect_timeout: Duration::from_secs(5),
            max_retries: 0,
            include_stream_usage: true,
            use_max_completion_tokens: false,
            supports_custom_temperature: true,
            reasoning_effort: None,
            supports_reasoning_effort_with_tools: None,
            thinking_field: None,
            supports_response_schema: None,
            supports_response_schema_with_tools: None,
            default_headers: None,
            extra_body: None,
            enable_thinking: None,
        }
    }

    /// The vendor, with what of its rules the configuration states.
    pub(crate) fn vendor(&self) -> Vendor {
        Vendor::Qwen {
            enable_thinking: self.enable_thinking,
        }
    }

    /// The OpenAI configuration the provider runs on.
    pub(crate) fn into_openai(self) -> crate::OpenAiConfig {
        into_openai!(self)
    }
}

/// Whether the service counts the reasoning of `model` in its token bound, as
/// it does from `qwen4-max` on.
fn bounds_reasoning(model: &str) -> bool {
    let version = model.strip_prefix("qwen").unwrap_or_default();
    let major = version.split(|c: char| !c.is_ascii_digit()).next();
    major.and_then(|major| major.parse::<u32>().ok()) >= Some(4)
}

impl fmt::Debug for QwenConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let api_key = if self.api_key.is_empty() {
            "none"
        } else {
            "hidden"
        };
        f.debug_struct("QwenConfig")
            .field("base_url", &crate::endpoint::shown_url(&self.base_url))
            .field("api_key", &api_key)
            .field("model", &self.model)
            .field("max_tokens", &self.max_tokens)
            .field("reasoning_effort", &self.reasoning_effort)
            .field("enable_thinking", &self.enable_thinking)
            .finish_non_exhaustive()
    }
}

// Python's `QwenConfig.model_dump(mode="json")`, read and written.
vendor_config_form!(QwenConfig, "a Qwen configuration, as a JSON object", enable_thinking: Option<bool>);

vendor_provider!(
    /// A Qwen model on Alibaba Model Studio (RFC §6.7): Python's
    /// `QwenAIProvider(config)`. A thinking setting goes as Qwen's
    /// `enable_thinking` and `thinking_budget`, and its listing is its
    /// catalogue, Model Studio publishing none.
    Qwen,
    QwenConfig
);

#[cfg(test)]
mod tests {
    use super::QwenConfig;

    #[test]
    fn a_model_that_bounds_its_reasoning_has_no_default_bound() {
        let bound = |model: &str| {
            let read = serde_json::json!({"api_key": "", "model": model});
            let read: QwenConfig = serde_json::from_value(read).unwrap();
            let built = QwenConfig::new("", model).max_tokens;
            assert_eq!(read.max_tokens, built, "{model}");
            built
        };
        for model in ["qwen4-max", "qwen4-35b-a3b", "qwen4.1-flash", "qwen10-max"] {
            assert_eq!(bound(model), None, "{model}");
        }
        for model in ["qwen3.7-max", "qwen-plus", "vendor/qwen4-max", ""] {
            assert_eq!(bound(model), Some(1024), "{model}");
        }
        let stated = r#"{"api_key": "", "model": "qwen4-max", "max_tokens": 1024}"#;
        let stated: QwenConfig = serde_json::from_str(stated).unwrap();
        assert_eq!(stated.max_tokens, Some(1024));
        let lifted = r#"{"api_key": "", "model": "qwen3.7-max", "max_tokens": null}"#;
        let lifted: QwenConfig = serde_json::from_str(lifted).unwrap();
        assert_eq!(lifted.max_tokens, None);
    }
}

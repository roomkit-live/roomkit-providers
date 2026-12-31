//! The provider and the configuration every vendor of the `OpenAI` wire
//! has, written once: Python's derivative classes inherit them.

/// A vendor's provider over [`crate::OpenAi`]: its rules, its name, its
/// catalogue; every request and answer as `OpenAI`'s wire carries them.
macro_rules! vendor_provider {
    ($(#[$doc:meta])* $provider:ident, $config:ident) => {
        $crate::vendor::vendor_provider!(@shared $(#[$doc])* $provider, $config);

        impl $provider {
            /// The provider `config` configures.
            ///
            /// # Errors
            ///
            /// A failure before any request: a configuration stating
            /// `supports_reasoning_effort_with_tools` where the vendor's
            /// own rule makes it moot, or `thinking_field` where the
            /// configuration takes none, as the provider sends reasoning
            /// where its vendor reads it; a key that is
            /// not ASCII, where the configuration refuses one; and what
            /// [`OpenAi::new`]($crate::OpenAi::new) refuses.
            pub fn new(config: $config) -> Result<Self, roomkit_ai::ProviderError> {
                Self::build(config, None)
            }

            $crate::vendor::vendor_provider!(@transport $config);

            fn build(config: $config, transport: Option<std::sync::Arc<dyn $crate::HttpTransport>>) -> Result<Self, roomkit_ai::ProviderError> {
                let vendor = config.vendor();
                let refused = |failure| {
                    let name = vendor.provider();
                    Err(roomkit_providers_client::Exit::unbuilt(name, &failure))
                };
                let tool_turn = config.supports_reasoning_effort_with_tools.is_some();
                if tool_turn && !$config::TAKES_TOOL_TURN_SETTING {
                    let config = stringify!($config);
                    return refused($crate::vendor::refused_tool_turn_setting(config));
                }
                if config.thinking_field.is_some() && !$config::TAKES_THINKING_FIELD {
                    let config = stringify!($config);
                    return refused($crate::vendor::refused_thinking_field(config));
                }
                if $config::ASCII_KEY && !config.api_key.is_ascii() {
                    return refused($crate::vendor::refused_key());
                }
                let inner = $crate::OpenAi::routed(config.into_openai(), vendor, transport)?;
                Ok(Self { inner })
            }

        }
    };
    ($(#[$doc:meta])* $provider:ident, $config:ident, built by its configuration) => {
        $crate::vendor::vendor_provider!(@shared $(#[$doc])* $provider, $config);

        impl $provider {
            /// The provider `config` configures.
            ///
            /// # Errors
            ///
            /// A failure before any request: what the configuration and
            /// [`OpenAi::new`]($crate::OpenAi::new) refuse.
            pub fn new(config: $config) -> Result<Self, roomkit_ai::ProviderError> {
                let inner = config.provider()?;
                Ok(Self { inner })
            }
        }
    };
    (@transport $config:ident) => {
        /// Use a trusted HTTP transport for all attempts, including streaming and listings.
        ///
        /// # Errors
        /// Returns the same configuration errors as [`Self::new`], ignoring proxy variables.
        pub fn with_transport(config: $config, transport: std::sync::Arc<dyn $crate::HttpTransport>) -> Result<Self, roomkit_ai::ProviderError> {
            Self::build(config, Some(transport))
        }
    };
    ($(#[$doc:meta])* $provider:ident, $config:ident, built with transport) => {
        $crate::vendor::vendor_provider!(@shared $(#[$doc])* $provider, $config);

        impl $provider {
            /// The provider `config` configures.
            ///
            /// # Errors
            /// A failure before any request, as for [`OpenAi::new`]($crate::OpenAi::new).
            pub fn new(config: $config) -> Result<Self, roomkit_ai::ProviderError> {
                Self::build(config, None)
            }

            $crate::vendor::vendor_provider!(@transport $config);

            fn build(config: $config, transport: Option<std::sync::Arc<dyn $crate::HttpTransport>>) -> Result<Self, roomkit_ai::ProviderError> {
                let inner = config.provider(transport)?;
                Ok(Self { inner })
            }
        }
    };
    (@shared $(#[$doc:meta])* $provider:ident, $config:ident) => {
        $(#[$doc])*
        #[derive(Clone, Debug)]
        pub struct $provider {
            inner: $crate::OpenAi,
        }

        impl $provider {
            /// The name the provider's failures carry: Python's `provider`.
            #[must_use]
            pub fn label(&self) -> &'static str {
                self.inner.label()
            }

            /// The provider a replay of recorded cases drives: as
            /// [`OpenAi::replaying`]($crate::OpenAi::replaying), its
            /// requests sent to `fake`, a loopback address, a date read
            /// against `clock`, the waits kept instead of taken.
            ///
            /// # Errors
            ///
            /// A `fake` that is no loopback address.
            #[cfg(feature = "replay")]
            #[doc(hidden)]
            pub fn replaying(
                self,
                fake: std::net::SocketAddr,
                clock: f64,
            ) -> Result<(Self, $crate::ReplayWaits), roomkit_ai::ProviderError> {
                let (inner, waits) = self.inner.replaying(fake, clock)?;
                Ok((Self { inner }, waits))
            }

            /// The `OpenAI` provider it runs on, for a replay of the cases
            /// captured on its Python provider.
            #[cfg(test)]
            pub(crate) fn openai_mut(&mut self) -> &mut $crate::OpenAi {
                &mut self.inner
            }
        }

        impl roomkit_ai::AiProvider for $provider {
            fn name(&self) -> &str {
                self.inner.name()
            }

            fn model_name(&self) -> &str {
                self.inner.model_name()
            }

            fn supports_vision(&self) -> bool {
                self.inner.supports_vision()
            }

            fn available_models() -> Vec<roomkit_ai::ModelInfo> {
                $config::VENDOR.models().to_vec()
            }

            fn catalog_entry(&self) -> Option<roomkit_ai::ModelInfo> {
                self.inner.catalog_entry()
            }

            async fn list_models(
                &self,
            ) -> Result<Vec<roomkit_ai::ModelInfo>, roomkit_ai::ProviderError> {
                self.inner.list_models().await
            }

            fn supports_streaming(&self) -> bool {
                true
            }

            fn supports_structured_streaming(&self) -> bool {
                true
            }

            fn supports_response_schema(&self) -> bool {
                self.inner.supports_response_schema()
            }

            fn supports_response_schema_with_tools(&self) -> bool {
                self.inner.supports_response_schema_with_tools()
            }

            fn max_tools(&self) -> Option<usize> {
                self.inner.max_tools()
            }

            async fn generate(
                &self,
                context: &roomkit_ai::AiContext,
            ) -> Result<roomkit_ai::AiResponse, roomkit_ai::ProviderError> {
                let response = self.inner.generate(context).await?;
                if !self.inner.vendor().repairs_arguments() {
                    return Ok(response);
                }
                Ok($crate::vendor::repaired_response(response, &context.tools))
            }

            fn generate_stream<'a>(
                &'a self,
                context: &'a roomkit_ai::AiContext,
            ) -> roomkit_ai::TextStream<'a> {
                self.inner.generate_stream(context)
            }

            fn generate_structured_stream<'a>(
                &'a self,
                context: &'a roomkit_ai::AiContext,
            ) -> roomkit_ai::ProviderStream<'a> {
                let stream = self.inner.generate_structured_stream(context);
                if !self.inner.vendor().repairs_arguments() {
                    return stream;
                }
                $crate::vendor::repaired_stream(stream, &context.tools)
            }
        }
    };
}

pub(crate) use vendor_provider;

/// The fields every vendor's configuration shares with
/// [`crate::OpenAiConfig`], as Python's derivative configs inherit them,
/// carried into the `OpenAI` configuration the provider runs on.
macro_rules! into_openai {
    ($config:expr) => {{
        let config = $config;
        $crate::OpenAiConfig {
            base_url: Some(config.base_url),
            max_tokens: config.max_tokens,
            timeout: config.timeout,
            connect_timeout: config.connect_timeout,
            max_retries: config.max_retries,
            include_stream_usage: config.include_stream_usage,
            use_max_completion_tokens: Some(config.use_max_completion_tokens),
            supports_custom_temperature: Some(config.supports_custom_temperature),
            reasoning_effort: config.reasoning_effort,
            supports_reasoning_effort_with_tools: config.supports_reasoning_effort_with_tools,
            thinking_field: config.thinking_field,
            default_headers: config.default_headers,
            extra_body: config.extra_body,
            supports_response_schema: config.supports_response_schema,
            supports_response_schema_with_tools: config.supports_response_schema_with_tools,
            ..$crate::OpenAiConfig::new(config.api_key, config.model)
        }
    }};
}

pub(crate) use into_openai;

/// A vendor's configuration read and written as the JSON form of its Python
/// class, a derivative of `OpenAIConfig`: `OpenAIConfig`'s members in its
/// order, the vendor's defaults for what a form leaves out, then the
/// vendor's own members, each typed, its default the configuration's own
/// when a form leaves it out, `null` read as `None`. The vendor's provider
/// speaks Chat Completions only: `api` is read as `"chat_completions"`
/// alone and `tool_namespace` as `null` alone, a namespace refused as Python
/// refuses it, and neither is written. The configuration says
/// whether it takes a thinking field (`TAKES_THINKING_FIELD`) and the
/// setting of a turn with tools (`TAKES_TOOL_TURN_SETTING`), each read only
/// as `null` where it takes none, as Python refuses any other value; whether
/// it refuses a key that is not ASCII (`ASCII_KEY`); and which model a form
/// that names none asks (`MODEL`, `None` where one is required). Each rule
/// of `OpenAiConfig`'s form holds otherwise: an object only, the timeouts in
/// seconds, the key written masked.
macro_rules! vendor_config_form {
    ($config:ident, $expecting:literal $(, $own:ident: $ty:ty)*) => {
        const _: () = {
            use std::collections::BTreeMap;
            use std::time::Duration;

            use roomkit::model::Metadata;
            use roomkit_providers_client::ObjectOnly;
            use serde::de::Error as _;
            use serde::{Deserialize, Deserializer, Serialize, Serializer};

            use $crate::config::form::{ApiForm, MASK, present, refused_namespace, seconds};
            use $crate::vendor::NOT_ASCII;

            fn defaults() -> $config {
                $config::new("", "")
            }
            fn base_url() -> String {
                defaults().base_url
            }
            fn timeout() -> Duration {
                defaults().timeout
            }
            fn connect_timeout() -> Duration {
                defaults().connect_timeout
            }
            fn max_retries() -> u32 {
                defaults().max_retries
            }
            fn include_stream_usage() -> bool {
                defaults().include_stream_usage
            }
            fn use_max_completion_tokens() -> bool {
                defaults().use_max_completion_tokens
            }
            fn supports_custom_temperature() -> bool {
                defaults().supports_custom_temperature
            }

            /// The configuration as it is read.
            #[derive(Deserialize)]
            #[serde(expecting = $expecting)]
            struct Form {
                api_key: String,
                #[serde(default = "base_url")]
                base_url: String,
                // Left out, the vendor's model; `null` is refused.
                #[serde(default, deserialize_with = "present")]
                model: Option<String>,
                // Left out, the configuration's default for the model; `null`, `None`.
                #[serde(default, deserialize_with = "present")]
                max_tokens: Option<Option<u32>>,
                #[serde(default = "timeout", deserialize_with = "seconds")]
                timeout: Duration,
                #[serde(default = "connect_timeout", deserialize_with = "seconds")]
                connect_timeout: Duration,
                #[serde(default = "max_retries")]
                max_retries: u32,
                #[serde(default = "include_stream_usage")]
                include_stream_usage: bool,
                #[serde(default = "use_max_completion_tokens")]
                use_max_completion_tokens: bool,
                #[serde(default = "supports_custom_temperature")]
                supports_custom_temperature: bool,
                #[serde(default)]
                reasoning_effort: Option<String>,
                #[serde(default)]
                default_headers: Option<BTreeMap<String, String>>,
                #[serde(default)]
                extra_body: Option<Metadata>,
                #[serde(default)]
                supports_response_schema: Option<bool>,
                #[serde(default)]
                supports_response_schema_with_tools: Option<bool>,
                #[serde(default)]
                supports_reasoning_effort_with_tools: Option<bool>,
                #[serde(default)]
                thinking_field: Option<String>,
                #[serde(default)]
                api: ApiForm,
                #[serde(default)]
                tool_namespace: Option<(String, String)>,
                $(
                    // Left out, the configuration's default; `null`, `None`.
                    #[serde(default, deserialize_with = "present")]
                    $own: Option<$ty>,
                )*
            }

            impl<'de> Deserialize<'de> for $config {
                /// From a JSON object only, as Python refuses a list or a
                /// number.
                fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                    let form = Form::deserialize(ObjectOnly(deserializer))?;
                    let namespace = form.tool_namespace.as_ref();
                    if let Some(refused) = refused_namespace(namespace, form.api) {
                        return Err(D::Error::custom(refused));
                    }
                    if form.api != ApiForm::ChatCompletions {
                        return Err(D::Error::custom(
                            "the vendor's provider speaks Chat Completions only: \
                             api=\"responses\" is not taken",
                        ));
                    }
                    if form.thinking_field.is_some() && !$config::TAKES_THINKING_FIELD {
                        return Err(D::Error::custom(
                            "the vendor's own rule decides thinking_field: it is left unset",
                        ));
                    }
                    let tool_turn = form.supports_reasoning_effort_with_tools.is_some();
                    if tool_turn && !$config::TAKES_TOOL_TURN_SETTING {
                        return Err(D::Error::custom(
                            "the vendor's own rule decides supports_reasoning_effort_with_tools: \
                             it is left unset",
                        ));
                    }
                    if $config::ASCII_KEY && !form.api_key.is_ascii() {
                        return Err(D::Error::custom(NOT_ASCII));
                    }
                    let Some(model) = form.model.or($config::MODEL.map(str::to_owned)) else {
                        return Err(D::Error::missing_field("model"));
                    };
                    Ok(Self {
                        api_key: form.api_key,
                        base_url: form.base_url,
                        max_tokens: form
                            .max_tokens
                            .unwrap_or_else(|| $config::new("", model.as_str()).max_tokens),
                        model,
                        timeout: form.timeout,
                        connect_timeout: form.connect_timeout,
                        max_retries: form.max_retries,
                        include_stream_usage: form.include_stream_usage,
                        use_max_completion_tokens: form.use_max_completion_tokens,
                        supports_custom_temperature: form.supports_custom_temperature,
                        reasoning_effort: form.reasoning_effort,
                        supports_reasoning_effort_with_tools: form
                            .supports_reasoning_effort_with_tools,
                        thinking_field: form.thinking_field,
                        supports_response_schema: form.supports_response_schema,
                        supports_response_schema_with_tools: form.supports_response_schema_with_tools,
                        default_headers: form.default_headers,
                        extra_body: form.extra_body,
                        $($own: form.$own.unwrap_or_else(|| defaults().$own),)*
                    })
                }
            }

            /// The configuration as it is written: Python's members, in
            /// Python's order.
            #[derive(Serialize)]
            struct Written<'c> {
                api_key: &'static str,
                base_url: &'c str,
                model: &'c str,
                max_tokens: Option<u32>,
                timeout: f64,
                connect_timeout: f64,
                max_retries: u32,
                include_stream_usage: bool,
                use_max_completion_tokens: bool,
                supports_custom_temperature: bool,
                reasoning_effort: Option<&'c str>,
                default_headers: Option<&'c BTreeMap<String, String>>,
                extra_body: Option<&'c Metadata>,
                supports_response_schema: Option<bool>,
                supports_response_schema_with_tools: Option<bool>,
                supports_reasoning_effort_with_tools: Option<bool>,
                thinking_field: Option<&'c str>,
                $($own: &'c $ty,)*
            }

            impl Serialize for $config {
                fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                    Written {
                        api_key: if self.api_key.is_empty() { "" } else { MASK },
                        base_url: &self.base_url,
                        model: &self.model,
                        max_tokens: self.max_tokens,
                        timeout: self.timeout.as_secs_f64(),
                        connect_timeout: self.connect_timeout.as_secs_f64(),
                        max_retries: self.max_retries,
                        include_stream_usage: self.include_stream_usage,
                        use_max_completion_tokens: self.use_max_completion_tokens,
                        supports_custom_temperature: self.supports_custom_temperature,
                        reasoning_effort: self.reasoning_effort.as_deref(),
                        default_headers: self.default_headers.as_ref(),
                        extra_body: self.extra_body.as_ref(),
                        supports_response_schema: self.supports_response_schema,
                        supports_response_schema_with_tools: self.supports_response_schema_with_tools,
                        supports_reasoning_effort_with_tools: self.supports_reasoning_effort_with_tools,
                        thinking_field: self.thinking_field.as_deref(),
                        $($own: &self.$own,)*
                    }
                    .serialize(serializer)
                }
            }
        };
    };
}

pub(crate) use vendor_config_form;

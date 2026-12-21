//! Azure routes each image operation to a named deployment. It shares
//! OpenAI's request, progress and billing semantics, but has no catalogue.

use std::{sync::Arc, time::Duration};

use roomkit_ai::ProviderError;
use roomkit_ai::image::{
    GenerateOptions, GenerateWithOptionsOptions, ImageCatalogEntry, ImageError, ImageProvider,
    ImageResult,
};
use roomkit_providers_client::{Exit, Failure, HttpTransport, endpoint::joined};
use serde::Deserialize;

use super::config::{five_seconds, two_minutes};
use super::{OpenAiImage, OpenAiImageConfig};
use crate::azure::resource_base;
use crate::config::form::seconds;

pub(super) const LABEL: &str = "azure";

fn version() -> String {
    "2025-04-01-preview".into()
}

/// An Azure OpenAI image deployment.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AzureImageConfig {
    /// Resource key sent in the `api-key` header.
    pub api_key: String,
    /// Resource URL or a deployment's target URI.
    pub azure_endpoint: String,
    /// API revision (defaults to `2025-04-01-preview`).
    #[serde(default = "version")]
    pub api_version: String,
    /// Deployment name.
    pub model: String,
    /// Rendering effort unless overridden by the request.
    pub quality: Option<String>,
    /// Default background.
    pub background: Option<String>,
    /// Default image encoding.
    pub output_format: Option<String>,
    /// Request timeout, two minutes by default.
    #[serde(default = "two_minutes", deserialize_with = "seconds")]
    pub timeout: Duration,
    /// Connection timeout, five seconds by default.
    #[serde(default = "five_seconds", deserialize_with = "seconds")]
    pub connect_timeout: Duration,
}

impl std::fmt::Debug for AzureImageConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AzureImageConfig")
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}

impl AzureImageConfig {
    /// Use the default image API version, timeouts and rendering settings.
    pub fn new(
        api_key: impl Into<String>,
        azure_endpoint: impl Into<String>,
        model: impl Into<String>,
    ) -> Self {
        Self {
            api_key: api_key.into(),
            azure_endpoint: azure_endpoint.into(),
            api_version: version(),
            model: model.into(),
            quality: None,
            background: None,
            output_format: None,
            timeout: two_minutes(),
            connect_timeout: five_seconds(),
        }
    }
}

/// Generation and editing through Azure OpenAI.
#[derive(Clone, Debug)]
pub struct AzureImage(OpenAiImage);

impl AzureImage {
    /// Use the native client.
    ///
    /// # Errors
    /// An invalid resource URL, key, deployment or timeout.
    pub fn new(config: AzureImageConfig) -> Result<Self, ProviderError> {
        Self::built(config, None)
    }

    /// Use a trusted transport for every image request.
    ///
    /// # Errors
    /// The same configuration errors as [`Self::new`].
    pub fn with_transport(
        config: AzureImageConfig,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, ProviderError> {
        Self::built(config, Some(transport))
    }

    fn built(
        config: AzureImageConfig,
        transport: Option<Arc<dyn HttpTransport>>,
    ) -> Result<Self, ProviderError> {
        let converted = OpenAiImageConfig {
            api_key: config.api_key,
            model: config.model,
            base_url: resource_base(&config.azure_endpoint),
            quality: config.quality,
            background: config.background,
            output_format: config.output_format,
            timeout: config.timeout,
            connect_timeout: config.connect_timeout,
            default_headers: None,
        };
        OpenAiImage::built(converted, transport, Some(&config.api_version))
            .map(Self)
            .map_err(|f| Exit::unbuilt(LABEL, &f))
    }

    #[cfg(feature = "replay")]
    #[doc(hidden)]
    pub fn replaying(
        self,
        fake: std::net::SocketAddr,
        clock: f64,
    ) -> Result<(Self, roomkit_providers_client::ReplayWaits), ProviderError> {
        self.0
            .replaying(fake, clock)
            .map(|(provider, waits)| (Self(provider), waits))
    }
}

pub(super) fn endpoint(
    config: &OpenAiImageConfig,
    version: &str,
    operation: &str,
) -> Result<reqwest::Url, Failure> {
    let invalid = || Failure::unbuilt("invalid Azure image endpoint or deployment");
    let base = config.base_url.as_deref().ok_or_else(invalid)?;
    if matches!(config.model.as_str(), "" | "." | "..") {
        return Err(invalid());
    }
    let mut url = joined(base, "/openai/deployments")?;
    url.path_segments_mut()
        .map_err(|()| invalid())?
        .pop_if_empty()
        .extend([config.model.as_str(), "images", operation]);
    url.query_pairs_mut().append_pair("api-version", version);
    Ok(url)
}

impl ImageProvider for AzureImage {
    fn name(&self) -> &'static str {
        "AzureImageProvider"
    }
    fn model_name(&self) -> &str {
        self.0.model_name()
    }
    fn supports_editing(&self) -> bool {
        true
    }
    fn available_models() -> Vec<ImageCatalogEntry> {
        Vec::new()
    }
    fn generate<'a>(
        &'a self,
        prompt: &'a str,
        options: GenerateOptions,
    ) -> impl Future<Output = Result<Vec<ImageResult>, ImageError>> + Send + 'a {
        self.0.generate(prompt, options)
    }
    fn generate_with_options<'a>(
        &'a self,
        prompt: &'a str,
        options: GenerateWithOptionsOptions,
    ) -> impl Future<Output = Result<Vec<ImageResult>, ImageError>> + Send + 'a {
        self.0.generate_with_options(prompt, options)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deployment_and_revision_stay_in_their_components() -> Result<(), ProviderError> {
        let mut config =
            AzureImageConfig::new("", "https://example.org/gateway/openai/v1", "my/model");
        config.api_version = "v1&extra=1".to_owned();
        let provider = AzureImage::new(config)?;
        assert_eq!(
            provider.0.edits.as_str(),
            "https://example.org/gateway/openai/deployments/my%2Fmodel/images/edits?api-version=v1%26extra%3D1"
        );
        assert!(provider.catalog_entry().is_none());
        Ok(())
    }
}

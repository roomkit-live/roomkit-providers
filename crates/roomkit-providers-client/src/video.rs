//! Asynchronous video generation. Persist job identifiers independently of clients.
use roomkit_ai::ProviderError;
use serde::{Deserialize, Serialize};

/// Lifecycle of a remote render. Only Completed has downloadable media.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VideoStatus {
    /// Accepted for rendering.
    Queued,
    /// Rendering.
    InProgress,
    /// The generated clip is available.
    Completed,
    /// The render failed.
    Failed,
}

/// A job can outlive the provider instance and the caller.
pub trait VideoJob {
    /// Stable opaque identifier used by subsequent lookups.
    fn id(&self) -> &str;
    /// The latest state observed by the caller.
    fn status(&self) -> VideoStatus;
}

/// The paid operation is separate from all resumable operations.
/// An interrupted submission must never be automatically repeated.
pub trait VideoGenerationProvider: Send + Sync {
    /// Prompt, references and generation settings.
    type Request: Sync;
    /// A resumable job with provider-specific metadata.
    type Job: VideoJob + Send;
    /// Submit one generation.
    fn create(
        &self,
        request: &Self::Request,
    ) -> impl Future<Output = Result<Self::Job, ProviderError>> + Send;
    /// Inspect a previously submitted job, including after a restart.
    fn get(&self, id: &str) -> impl Future<Output = Result<Self::Job, ProviderError>> + Send;
    /// Download the finished clip.
    fn download(&self, id: &str) -> impl Future<Output = Result<Vec<u8>, ProviderError>> + Send;
}

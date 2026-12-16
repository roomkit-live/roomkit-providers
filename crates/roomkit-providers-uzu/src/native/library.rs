//! Explicit checkpoint acquisition, independent of chat sessions.
use super::{DownloadPhase, Engine, Model, ProviderError, error, local_chat};
use crate::{ManagedModel, Uzu};
use std::{pin::pin, time::Duration};
use tokio_util::sync::CancellationToken;
use uzu::{
    storage::DownloadState,
    types::model::{ModelAccessibility, ModelSource},
};

const IN_USE: &str = "This Mirai model is in use. Close its sessions and downloads, then try again";

impl Uzu {
    async fn library_resources(
        &self,
    ) -> Result<tokio::sync::RwLockReadGuard<'_, super::Resources>, ProviderError> {
        let resources = self.runtime.resources.read().await;
        if self.runtime.closed.is_cancelled() {
            return Err(error("Uzu provider is closed"));
        }
        Ok(resources)
    }

    /// Load the configured checkpoint before the first turn, respecting `download_missing`.
    ///
    /// # Errors
    /// The model is missing, incompatible or cannot be loaded on this device.
    pub async fn prepare_model(&self) -> Result<roomkit_ai::ModelInfo, ProviderError> {
        let resources = self.library_resources().await?;
        let engine = resources.engine(&self.config).await?;
        let model = resources
            .model
            .get_or_try_init(|| super::describe(engine, &self.config.model))
            .await?;
        resources
            .instance
            .get_or_try_init(|| super::load(engine, &model.model, &self.config))
            .await?;
        Ok(super::model_entry(engine, &model.model).await)
    }

    /// Read the configured model's capabilities from the local catalogue without fetching weights.
    ///
    /// # Errors
    /// The selected identifier cannot be resolved to a local chat model.
    pub async fn configured_model_info(&self) -> Result<roomkit_ai::ModelInfo, ProviderError> {
        let resources = self.library_resources().await?;
        let engine = resources.engine(&self.config).await?;
        let model = engine
            .model(self.config.model.clone())
            .await
            .map_err(error)?
            .filter(local_chat)
            .ok_or_else(|| error("Unknown Mirai chat model"))?;
        Ok(super::model_entry(engine, &model).await)
    }

    /// List downloadable chat models and reconcile their checkpoint state with disk.
    ///
    /// # Errors
    /// The registry or the storage manager could not be opened.
    pub async fn managed_models(&self) -> Result<Vec<ManagedModel>, ProviderError> {
        let resources = self.library_resources().await?;
        let engine = resources.engine(&self.config).await?;
        let models = engine.models().await.map_err(error)?;
        let states = engine.download_states().await.map_err(error)?;
        let mut entries = Vec::new();
        for model in models.into_iter().filter(local_chat) {
            let (Some(revision), Some(state)) = (revision(&model), states.get(&model.identifier))
            else {
                continue;
            };
            let info = super::model_entry(engine, &model).await;
            entries.push(ManagedModel {
                id: model.identifier.clone(),
                aliases: vec![model.identifier.clone()],
                revision: revision.to_owned(),
                bytes: bytes(state).1,
                quantization: model.quantization.as_ref().map(|q| q.method.clone()),
                installed: state.is_downloaded(),
                context_window: info.context_window,
                capabilities: info.capabilities,
            });
        }
        entries.sort_by(|left, right| left.id.cmp(&right.id));
        Ok(entries)
    }

    /// Download the chosen revision and report received and total bytes. Cancellation pauses
    /// the underlying transfer so a later installation can resume it.
    ///
    /// # Errors
    /// The checkpoint has changed, the transfer failed or the caller cancelled it.
    pub async fn install_model(
        &self,
        id: &str,
        revision: &str,
        cancel: &CancellationToken,
        progress: impl Fn(u64, u64) + Send + Sync,
    ) -> Result<(), ProviderError> {
        let resources = self.library_resources().await?;
        let (engine, model) = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(error("Download cancelled")),
            result = async {
                let engine = resources.engine(&self.config).await?;
                let model = checkpoint(engine, id, revision).await?;
                Ok::<_, ProviderError>((engine, model))
            } => result?,
        };
        download(engine, &model, cancel, progress).await
    }

    /// Remove a complete, named checkpoint using the registry's storage locks.
    ///
    /// # Errors
    /// The revision changed, is in use by a session or a download, or is no longer installed.
    pub async fn remove_model(&self, id: &str, revision: &str) -> Result<(), ProviderError> {
        let resources = self.library_resources().await?;
        let engine = resources.engine(&self.config).await?;
        let model = checkpoint(engine, id, revision).await?;
        let downloader = engine.downloader(&model).map_err(error)?;
        if !downloader.state().await.map_err(error)?.is_downloaded() {
            return Err(error("This Mirai revision is no longer installed"));
        }
        // Uzu waits without limit for every session on the checkpoint, including this
        // provider's own. Report the conflict so the caller can close them.
        let mut delete = pin!(downloader.delete());
        loop {
            tokio::select! {
                biased;
                result = &mut delete => return result.map_err(error),
                () = tokio::time::sleep(Duration::from_millis(200)) => {}
            }
            let state = downloader.state().await.map_err(error)?;
            if matches!(state.phase, DownloadPhase::Waiting {}) {
                downloader.stop().await.map_err(error)?;
                // The lock may have been released just before the stop.
                return delete.await.map_err(|_| error(IN_USE));
            }
        }
    }
}

/// The commit the registry pins this checkpoint to.
fn revision(model: &Model) -> Option<&str> {
    match &model.accessibility {
        ModelAccessibility::OnDevice {
            source: ModelSource::Registry { commit_hash },
        } => Some(commit_hash),
        ModelAccessibility::OnDevice { .. } | ModelAccessibility::Remote {} => None,
    }
}

/// Received and total bytes. The total is zero until the repository's files are listed.
fn bytes(state: &DownloadState) -> (u64, u64) {
    (
        state.downloaded_bytes.max(0).cast_unsigned(),
        state.total_bytes.unwrap_or(0).max(0).cast_unsigned(),
    )
}

async fn checkpoint(engine: &Engine, id: &str, revision: &str) -> Result<Model, ProviderError> {
    engine
        .model(id.to_owned())
        .await
        .map_err(error)?
        .filter(local_chat)
        .filter(|m| self::revision(m) == Some(revision))
        .ok_or_else(|| error("This Mirai checkpoint changed. Refresh the model library."))
}

pub(super) async fn download(
    engine: &Engine,
    model: &Model,
    cancel: &CancellationToken,
    mut progress: impl FnMut(u64, u64),
) -> Result<(), ProviderError> {
    if cancel.is_cancelled() {
        return Err(error("Download cancelled"));
    }
    let downloader = engine.downloader(model).map_err(error)?;
    let mut report = |state: &DownloadState| {
        let (received, total) = bytes(state);
        progress(received, total);
    };
    let initial = downloader.state().await.map_err(error)?;
    report(&initial);
    if initial.is_downloaded() {
        return Ok(());
    }
    let stream = engine.download(model).await.map_err(error)?;
    loop {
        let state = tokio::select! {
            biased;
            () = cancel.cancelled() => {
                downloader.stop().await.map_err(error)?;
                return Err(error("Download cancelled"));
            }
            state = stream.next() => state,
        };
        let Some(state) = state else { break };
        report(&state);
        if matches!(state.phase, DownloadPhase::Waiting {}) {
            downloader.stop().await.map_err(error)?;
            return Err(error(IN_USE));
        }
    }
    let state = downloader.state().await.map_err(error)?;
    match state.phase {
        DownloadPhase::Downloaded {} => Ok(()),
        DownloadPhase::Error { message } => {
            Err(error(format!("Uzu model download failed: {message}")))
        }
        DownloadPhase::NotDownloaded {}
        | DownloadPhase::Waiting {}
        | DownloadPhase::Downloading {} => Err(error(format!(
            "Uzu model download stopped: {}",
            state.name()
        ))),
    }
}

//! Explicit checkpoint acquisition, independent of chat sessions.
use super::{DownloadPhase, Engine, Model, ProviderError, error, local_chat};
use crate::{ManagedModel, Uzu};
use tokio_util::sync::CancellationToken;

impl Uzu {
    /// Read the configured model's capabilities from the local catalogue without fetching weights.
    ///
    /// # Errors
    /// The selected identifier cannot be resolved to a local chat model.
    pub async fn configured_model_info(&self) -> Result<roomkit_ai::ModelInfo, ProviderError> {
        let resources = self.runtime.resources.read().await;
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
        let resources = self.runtime.resources.read().await;
        let engine = resources.engine(&self.config).await?;
        let mut entries = Vec::new();
        for model in engine
            .refresh_models()
            .await
            .map_err(error)?
            .into_iter()
            .filter(local_chat)
        {
            let (Some(id), Some(revision)) = (
                model.repo_ids().into_iter().next(),
                model.checkpoint_version(),
            ) else {
                continue;
            };
            let Some(state) = engine.download_state(&model).await else {
                continue;
            };
            let installed = engine.model_path(&model).await.is_some();
            let info = super::model_entry(engine, &model).await;
            entries.push(ManagedModel {
                id,
                aliases: model
                    .repo_ids()
                    .into_iter()
                    .chain([model.identifier.clone()])
                    .collect(),
                revision,
                bytes: state.total_bytes.max(0).cast_unsigned(),
                quantization: model.quantization.as_ref().map(|q| q.method.clone()),
                installed,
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
        let resources = self.runtime.resources.read().await;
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
    /// The revision changed, is in use by a download, or is no longer installed.
    pub async fn remove_model(&self, id: &str, revision: &str) -> Result<(), ProviderError> {
        let resources = self.runtime.resources.read().await;
        let engine = resources.engine(&self.config).await?;
        let model = checkpoint(engine, id, revision).await?;
        if engine.model_path(&model).await.is_none() {
            return Err(error("This Mirai revision is no longer installed"));
        }
        engine.downloader(&model).delete().await.map_err(error)
    }
}

async fn checkpoint(engine: &Engine, id: &str, revision: &str) -> Result<Model, ProviderError> {
    engine
        .model(id.to_owned())
        .await
        .map_err(error)?
        .filter(local_chat)
        .filter(|m| m.checkpoint_version().as_deref() == Some(revision))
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
    let initial = engine.ready_download_state(model).await.map_err(error)?;
    progress(
        initial.downloaded_bytes.max(0).cast_unsigned(),
        initial.total_bytes.max(0).cast_unsigned(),
    );
    if matches!(initial.phase, DownloadPhase::Downloaded {}) {
        return Ok(());
    }
    if matches!(initial.phase, DownloadPhase::Locked { .. }) {
        return Err(error("Another process is downloading this model"));
    }
    let stream = engine.download(model).await.map_err(error)?;
    loop {
        let state = tokio::select! {
            biased;
            () = cancel.cancelled() => {
                engine.downloader(model).pause().await.map_err(error)?;
                return Err(error("Download cancelled"));
            }
            state = stream.next() => state,
        };
        let Some(state) = state else { break };
        progress(
            state.downloaded_bytes.max(0).cast_unsigned(),
            state.total_bytes.max(0).cast_unsigned(),
        );
        if matches!(state.phase, DownloadPhase::Locked { .. }) {
            return Err(error("Another process is downloading this model"));
        }
    }
    let state = engine.ready_download_state(model).await.map_err(error)?;
    match state.phase {
        DownloadPhase::Downloaded {} => Ok(()),
        DownloadPhase::Error { message } => {
            Err(error(format!("Uzu model download failed: {message}")))
        }
        DownloadPhase::NotDownloaded { .. }
        | DownloadPhase::Downloading { .. }
        | DownloadPhase::Paused { .. }
        | DownloadPhase::Locked { .. }
        | DownloadPhase::Initializing { .. } => Err(error(format!(
            "Uzu model download stopped: {}",
            state.name()
        ))),
    }
}

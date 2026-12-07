//! A checkpoint belongs to one room. Accept a restored prefix only after matching
//! the authoritative request, exactly as for an in-memory continuation.
use super::{
    CachedChat, ChatInstance, Engine,
    capabilities::{Capabilities, Replay},
    tools::Tools,
};
use crate::{Uzu, UzuConfig};
use serde_json::{Value, json};
use std::{
    io,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};
use uzu::types::session::chat::ChatMessage;

pub(super) fn path(config: &UzuConfig, room: Option<&str>) -> Option<PathBuf> {
    let room = room.filter(|id| !id.trim().is_empty() && config.persist_kv_cache)?;
    let directory = config.checkpoint_dir.clone().or_else(|| {
        config
            .cache_dir
            .as_ref()
            .map(PathBuf::from)
            .or_else(uzu::storage::default_base_path)
            .map(|base| base.join("uzu-checkpoints"))
    })?;
    Some(directory.join(Uzu::checkpoint_filename(room)))
}

impl CachedChat {
    pub(super) async fn extend(
        &mut self,
        messages: &mut Vec<ChatMessage>,
        tools: &Tools,
        current: Option<&Capabilities>,
    ) -> Result<(), Value> {
        let history = self.session.messages().await;
        self.replay.extend(messages, history, tools, current)
    }
}

pub(super) async fn restore(
    path: &Path,
    engine: &Engine,
    instance: &ChatInstance,
    messages: &mut Vec<ChatMessage>,
    tools: &Tools,
    current: Option<&Capabilities>,
) -> Result<Option<CachedChat>, Value> {
    let invalid = || json!({"reason":"checkpoint_unavailable"});
    let parent = path.parent().ok_or_else(invalid)?;
    for (entry, directory) in [(parent, true), (path, false)] {
        match std::fs::symlink_metadata(entry) {
            Ok(info) if (directory && info.is_dir()) || (!directory && info.is_file()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            _ => return Err(invalid()),
        }
    }
    let session = engine
        .chat_with_instance(instance)
        .await
        .map_err(|_| invalid())?;
    let bytes = session
        .restore_checkpoint_with_metadata(path)
        .await
        .map_err(|err| {
            tracing::debug!(error = %err, "Could not restore Uzu session checkpoint");
            invalid()
        })?;
    let replay = serde_json::from_slice::<Replay>(&bytes)
        .or_else(|_| {
            // Checkpoints written before capability updates stored only tool positions.
            serde_json::from_slice(&bytes).map(|positions| {
                let mut replay = Replay::default();
                replay.tool_replies = positions;
                replay
            })
        })
        .map_err(|_| invalid())?;
    let mut chat = CachedChat { session, replay };
    chat.extend(messages, tools, current).await?;
    Ok(Some(chat))
}

pub(super) async fn save(
    path: &Path,
    chat: &CachedChat,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)?;
    if !std::fs::symlink_metadata(parent)?.is_dir() {
        return Err(io::Error::from(io::ErrorKind::NotADirectory).into());
    }
    let data = serde_json::to_vec(&chat.replay)?;
    chat.session
        .save_checkpoint_with_metadata(path, data)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkpoints_default_on_only_for_identified_rooms_and_honor_the_opt_out() {
        let root = tempfile::tempdir().unwrap();
        let mut config = UzuConfig {
            cache_dir: Some(root.path().to_string_lossy().into_owned()),
            ..Default::default()
        };
        let name = Uzu::checkpoint_filename("../room");
        assert_eq!(
            path(&config, Some("../room")).unwrap(),
            root.path().join("uzu-checkpoints").join(&name)
        );
        assert!(path(&config, None).is_none());
        assert!(path(&config, Some(" ")).is_none());
        config.checkpoint_dir = Some(root.path().join("project"));
        assert_eq!(
            path(&config, Some("../room")).unwrap(),
            root.path().join("project").join(name)
        );
        config.persist_kv_cache = false;
        assert!(path(&config, Some("../room")).is_none());
        assert_eq!(root.path().read_dir().unwrap().count(), 0);
    }
}

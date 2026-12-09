//! Configure the target model and its optional speculative decoder for the same window.
use std::{fs, path::Path};

use roomkit_ai::ProviderError;
use tempfile::TempDir;
use uzu::{
    engine::Engine,
    session::chat::ChatInstance,
    types::{
        basic::ContextLength,
        model::{Checkpoint, Model, ModelAccessibility, ModelSource},
        session::chat::ChatConfig,
    },
};

use crate::error;

pub(super) struct Loaded {
    pub(super) instance: ChatInstance,
    // Uzu can read the tokenizer and vision assets when creating later sessions.
    // The links in this directory need the managed checkpoint to stay in place.
    _target_directory: Option<(TempDir, Checkpoint)>,
}

pub(super) async fn load(
    engine: &Engine,
    model: &Model,
    window: Option<u32>,
) -> Result<Loaded, ProviderError> {
    let mut config = ChatConfig::default();
    let mut model = model.clone();
    let mut target_directory = None;
    if let Some(window) = window {
        let info = engine.chat_model_info(&model).await.map_err(error)?;
        if let Some(max) = info.and_then(|m| m.context_length)
            && window > max
        {
            return Err(error(format!(
                "Requested context window {window} exceeds the model maximum of {max} tokens"
            )));
        }
        let checkpoint = engine.checkpoint(&model).await.map_err(error)?;
        let path = checkpoint.path().to_owned();
        let directory = tokio::task::spawn_blocking(move || target_directory_for(&path, window))
            .await
            .map_err(error)??;
        if let Some(dir) = directory {
            model.accessibility = ModelAccessibility::OnDevice {
                source: ModelSource::Filesystem {
                    path: dir.path().to_string_lossy().into_owned(),
                },
            };
            target_directory = Some((dir, checkpoint));
        }
        config = config.with_context_length(ContextLength::Custom {
            length: i64::from(window),
        });
    }
    let instance = engine.chat_instance(model, config).await.map_err(error)?;
    Ok(Loaded {
        instance,
        _target_directory: target_directory,
    })
}

fn target_directory_for(checkpoint: &Path, window: u32) -> Result<Option<TempDir>, ProviderError> {
    let draft = checkpoint.join("speculator");
    if !draft.try_exists().map_err(error)? {
        return Ok(None);
    }
    let descriptor: serde_json::Value =
        serde_json::from_slice(&fs::read(draft.join("config.json")).map_err(error)?)
            .map_err(error)?;
    if descriptor
        .pointer("/draft_config/rope_config/max_sequence_length")
        .and_then(serde_json::Value::as_u64)
        .is_some_and(|limit| u64::from(window) <= limit)
    {
        return Ok(None);
    }

    // Uzu loads a "speculator" subdirectory automatically. A custom
    // capacity above its RoPE table exceeds the combined model limit.
    // Give Uzu the target checkpoint alone, without editing or copying weights.
    let dir = tempfile::Builder::new()
        .prefix("roomkit-uzu-target-")
        .tempdir()
        .map_err(error)?;
    let source = checkpoint.canonicalize().map_err(error)?;
    for entry in fs::read_dir(source).map_err(error)? {
        let entry = entry.map_err(error)?;
        if entry.file_name() != "speculator" {
            std::os::unix::fs::symlink(entry.path(), dir.path().join(entry.file_name()))
                .map_err(error)?;
        }
    }
    Ok(Some(dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_larger_window_keeps_weights_and_vision_but_omits_the_shorter_draft() {
        let checkpoint = tempfile::tempdir().unwrap();
        let path = checkpoint.path();
        fs::create_dir(path.join("speculator")).unwrap();
        fs::write(
            path.join("speculator/config.json"),
            br#"{"draft_config":{"rope_config":{"max_sequence_length":262144}}}"#,
        )
        .unwrap();
        fs::write(path.join("model.safetensors"), b"weights").unwrap();
        fs::create_dir(path.join("assets")).unwrap();
        assert!(target_directory_for(path, 262_144).unwrap().is_none());
        let target = target_directory_for(path, 1_048_576).unwrap().unwrap();
        assert!(!target.path().join("speculator").exists());
        assert!(target.path().join("assets").is_dir());
        assert_eq!(
            fs::read(target.path().join("model.safetensors")).unwrap(),
            b"weights"
        );
        assert!(path.join("speculator/config.json").is_file());
    }
}

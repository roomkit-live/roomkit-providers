//! Find a model the user already downloaded, without Hub I/O.
use std::{env, path::PathBuf};

/// Where the Hugging Face cache keeps one revision of an `owner/name`
/// repository. The folder may not exist. `None` when no cache can be located.
pub fn hub_snapshot(repository: &str, revision: &str) -> Option<PathBuf> {
    Some(
        hub()?
            .join(format!("models--{}", repository.replace('/', "--")))
            .join("snapshots")
            .join(revision),
    )
}

fn hub() -> Option<PathBuf> {
    if let Some(path) = env::var_os("HF_HUB_CACHE").or_else(|| env::var_os("HUGGINGFACE_HUB_CACHE"))
    {
        return Some(path.into());
    }
    let home = env::var_os("HF_HOME").map(PathBuf::from).or_else(|| {
        let cache = env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| env::home_dir().map(|p| p.join(".cache")))?;
        Some(cache.join("huggingface"))
    })?;
    Some(home.join("hub"))
}

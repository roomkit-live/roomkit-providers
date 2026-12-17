//! Local recording paths and storage of the closed artifact (§12.8.10).
use roomkit::{
    ChannelError,
    video::{VideoRecordingConfig, VideoRecordingResult},
};
use std::{
    fs,
    io::ErrorKind,
    path::{Component, Path},
};

pub(super) fn destination(
    session: &str,
    id: &str,
    config: &VideoRecordingConfig,
) -> Result<(String, String), ChannelError> {
    // Restrict output to single-file containers. A playlist muxer could leave
    // segments outside the one file passed to the recording cipher.
    let extension = match config.format.as_str() {
        "mp4v" => "mp4",
        value @ ("mp4" | "mkv" | "avi" | "mov") => value,
        _ => return Err("expected a video container extension (mp4, mkv, avi or mov)".into()),
    };
    let storage = if config.storage.is_empty() {
        "recordings"
    } else {
        &config.storage
    };
    if storage.contains("://") {
        return Err("recording storage must be a directory, not a URL".into());
    }
    let directory = Path::new(storage);
    if directory.components().any(|c| c == Component::ParentDir) {
        return Err("recording storage must not contain '..'".into());
    }
    let prefix: String = session
        .chars()
        .take(16)
        .map(|c| {
            if c.is_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let stamp = jiff::Timestamp::now().strftime("%Y%m%dT%H%M%S");
    fs::create_dir_all(directory)?;
    let path = directory
        .canonicalize()?
        .join(format!("{prefix}_{stamp}_{id}.{extension}"))
        .into_os_string()
        .into_string()
        .map_err(|_| "non-UTF-8 recording path")?;
    Ok((path, extension.to_owned()))
}

fn remove_plaintext(path: &str) -> Result<(), ChannelError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

pub(super) fn store(
    config: &VideoRecordingConfig,
    result: &mut VideoRecordingResult,
) -> Result<(), ChannelError> {
    if let Some(cipher) = &config.encryption {
        let Ok(encrypted) = cipher.encrypt_file(&result.url) else {
            tracing::error!("video encryption failed, discarding the plaintext");
            remove_plaintext(&result.url)?;
            result.url.clear();
            return Ok(());
        };
        if encrypted != result.url {
            remove_plaintext(&result.url)?;
        }
        result.url = encrypted;
        result
            .metadata
            .insert("encryption".into(), cipher.name().into());
    } else if config.storage_encrypted_at_rest {
        result
            .metadata
            .insert("encryption".into(), "storage".into());
    }
    result.size_bytes = match fs::metadata(&result.url) {
        Ok(file) => file.len(),
        Err(e) if e.kind() == ErrorKind::NotFound => 0,
        Err(e) => return Err(e.into()),
    };
    Ok(())
}

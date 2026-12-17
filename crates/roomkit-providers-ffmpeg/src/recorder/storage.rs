//! Storage shared by session and room recorders (§12.8.10, §12.11).
use roomkit::{
    ChannelError,
    video::{VideoRecordingConfig, VideoRecordingResult},
    voice::pipeline::RecordingEncryption,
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
    let path = resolve(
        &config.storage,
        &format!("{prefix}_{stamp}_{id}.{extension}"),
    )?;
    Ok((path, extension.to_owned()))
}

pub(super) fn resolve(storage: &str, filename: &str) -> Result<String, ChannelError> {
    let storage = if storage.is_empty() {
        "recordings"
    } else {
        storage
    };
    if storage.contains("://") {
        return Err("recording storage must be a directory, not a URL".into());
    }
    let directory = Path::new(storage);
    if directory.components().any(|c| c == Component::ParentDir) {
        return Err("recording storage must not contain '..'".into());
    }
    fs::create_dir_all(directory)?;
    Ok(directory
        .canonicalize()?
        .join(filename)
        .into_os_string()
        .into_string()
        .map_err(|_| "non-UTF-8 recording path")?)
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
    let (url, size) = protect(&result.url, config.encryption.as_deref())?;
    result.url = url;
    result.size_bytes = size;
    if let Some(cipher) = &config.encryption {
        if !result.url.is_empty() {
            result
                .metadata
                .insert("encryption".into(), cipher.name().into());
        }
    } else if config.storage_encrypted_at_rest {
        result
            .metadata
            .insert("encryption".into(), "storage".into());
    }
    Ok(())
}

pub(super) fn protect(
    path: &str,
    cipher: Option<&dyn RecordingEncryption>,
) -> Result<(String, u64), ChannelError> {
    let url = if let Some(cipher) = cipher {
        let Ok(encrypted) = cipher.encrypt_file(path) else {
            tracing::error!("recording encryption failed, discarding the plaintext");
            remove_plaintext(path)?;
            return Ok((String::new(), 0));
        };
        if encrypted != path {
            remove_plaintext(path)?;
        }
        encrypted
    } else {
        path.to_owned()
    };
    let size = match fs::metadata(&url) {
        Ok(file) => file.len(),
        Err(e) if e.kind() == ErrorKind::NotFound => 0,
        Err(e) => return Err(e.into()),
    };
    Ok((url, size))
}

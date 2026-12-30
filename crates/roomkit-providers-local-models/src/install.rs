//! Fetch, verify and install a local model's files.
use crate::{LocalModel, LocalModelError, ModelFile, models_root};
use bzip2::read::MultiBzDecoder;
use flate2::read::MultiGzDecoder;
use sha2::{Digest, Sha256};
use std::{
    error::Error,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::io::AsyncWriteExt;

/// Written last into a model's directory, with the SHA-256 of every file it was
/// built from: a model whose pinned files changed reads as not downloaded.
/// `RoomKit`'s Python reads and writes the same file.
const COMPLETE_MARKER: &str = ".roomkit-complete";
const TIMEOUT: Duration = Duration::from_secs(60);

pub(crate) fn is_installed(target: &Path, model: &LocalModel) -> bool {
    fs::read_to_string(target.join(COMPLETE_MARKER)).is_ok_and(|marker| {
        marker
            .split_whitespace()
            .eq(model.files.iter().map(ModelFile::sha256))
    })
}

/// Download a model's files unless they are already there, and return its
/// directory. `models_dir` is the default one when none is given.
///
/// Every file is checked against its pinned SHA-256, and the directory only ever
/// appears complete. A download that is dropped leaves nothing behind.
///
/// # Errors
/// A file could not be fetched or installed, or did not match its SHA-256.
pub async fn download_local_model(
    model: &LocalModel,
    models_dir: Option<&Path>,
) -> Result<PathBuf, LocalModelError> {
    let target = models_root(models_dir)?.join(&model.name);
    if !is_installed(&target, model) {
        install(&client()?, &target, model).await?;
    }
    Ok(target)
}

fn client() -> Result<reqwest::Client, LocalModelError> {
    let tls = roomkit_providers_http::tls_config().map_err(|e| failed("cannot set up TLS", &e))?;
    reqwest::Client::builder()
        .tls_backend_preconfigured(tls)
        // A release redirects to the storage that holds its files.
        .https_only(true)
        .user_agent("roomkit-local-models")
        .connect_timeout(TIMEOUT)
        .read_timeout(TIMEOUT)
        .build()
        .map_err(|e| failed("cannot set up the HTTP client", &e))
}

async fn install(
    http: &reqwest::Client,
    target: &Path,
    model: &LocalModel,
) -> Result<(), LocalModelError> {
    let name = &model.name;
    let step = format!("cannot install {name} into {}", target.display());
    let cannot = |error: std::io::Error| failed(&step, &error);
    let parent = target.parent().unwrap_or(target);
    fs::create_dir_all(parent).map_err(cannot)?;
    let tmp = tempfile::Builder::new()
        .prefix(&format!(".{name}-"))
        .tempdir_in(parent)
        .map_err(cannot)?;
    let staging = tmp.path().join("model");
    fs::create_dir(&staging).map_err(cannot)?;
    for file in &model.files {
        if file.is_archive() {
            let archive = tmp.path().join(file.name());
            fetch(http, file.url(), file.sha256(), &archive).await?;
            extract(archive, staging.clone()).await?;
        } else if let Some(name) = file.decompressed() {
            let packed = tmp.path().join(file.name());
            fetch(http, file.url(), file.sha256(), &packed).await?;
            decompress(packed, staging.join(name)).await?;
        } else {
            let dest = staging.join(file.name());
            fetch(http, file.url(), file.sha256(), &dest).await?;
        }
    }
    let digests: Vec<_> = model.files.iter().map(ModelFile::sha256).collect();
    fs::write(staging.join(COMPLETE_MARKER), digests.join("\n") + "\n").map_err(cannot)?;
    if target.exists() && !is_installed(target, model) {
        // An older version, removed with the temporary directory.
        fs::rename(target, tmp.path().join("previous")).map_err(cannot)?;
    }
    match fs::rename(&staging, target) {
        // Another process installed the same model meanwhile: use it.
        Err(_) if is_installed(target, model) => Ok(()),
        renamed => renamed.map_err(cannot),
    }
}

async fn fetch(
    http: &reqwest::Client,
    url: &str,
    sha256: &str,
    dest: &Path,
) -> Result<(), LocalModelError> {
    // Custom sources can have signatures on the initial URL too.
    let name = dest.file_name().unwrap_or_default().to_string_lossy();
    tracing::info!(%name, "downloading a model file");
    let step = format!("cannot download {name}");
    // The error of a redirect would name the storage's signed URL.
    let unfetched = |error: reqwest::Error| failed(&step, &error.without_url());
    let unwritten = |error: std::io::Error| failed(&step, &error);
    let answer = http.get(url).send().await;
    let answer = answer.and_then(reqwest::Response::error_for_status);
    let mut answer = answer.map_err(unfetched)?;
    let mut out = tokio::fs::File::create(dest).await.map_err(unwritten)?;
    let mut digest = Sha256::new();
    while let Some(chunk) = answer.chunk().await.map_err(unfetched)? {
        digest.update(&chunk);
        out.write_all(&chunk).await.map_err(unwritten)?;
    }
    out.flush().await.map_err(unwritten)?;
    let actual = hex(&digest.finalize());
    if actual == sha256 {
        return Ok(());
    }
    Err(LocalModelError::Download(format!(
        "{name}: SHA-256 {actual} does not match the pinned {sha256}; refusing to install it"
    )))
}

async fn extract(archive: PathBuf, dest: PathBuf) -> Result<(), LocalModelError> {
    let step = format!("cannot extract {}", archive.display());
    unpack(step, move || {
        let file = fs::File::open(&archive)?;
        // `unpack` leaves out an entry that would land outside `dest`.
        tar::Archive::new(MultiBzDecoder::new(file)).unpack(dest)?;
        fs::remove_file(archive)
    })
    .await
}

async fn decompress(packed: PathBuf, dest: PathBuf) -> Result<(), LocalModelError> {
    let step = format!("cannot decompress {}", packed.display());
    unpack(step, move || {
        let mut content = MultiGzDecoder::new(fs::File::open(&packed)?);
        std::io::copy(&mut content, &mut fs::File::create(dest)?)?;
        fs::remove_file(packed)
    })
    .await
}

async fn unpack(
    step: String,
    work: impl FnOnce() -> std::io::Result<()> + Send + 'static,
) -> Result<(), LocalModelError> {
    match tokio::task::spawn_blocking(work).await {
        Ok(done) => done.map_err(|e| failed(&step, &e)),
        Err(panicked) => Err(failed(&step, &panicked)),
    }
}

fn hex(digest: &[u8]) -> String {
    digest.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// The error of a step, with each of its causes.
fn failed(step: &str, error: &dyn Error) -> LocalModelError {
    let mut message = format!("{step}: {error}");
    let mut cause = error.source();
    while let Some(error) = cause {
        let _ = write!(message, ": {error}");
        cause = error.source();
    }
    LocalModelError::Download(message)
}

#[cfg(test)]
mod tests;

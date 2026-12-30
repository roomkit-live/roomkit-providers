//! Local model files: download them once while online, then run with no network.
//!
//! These are the models of `roomkit.local_models` in `RoomKit`'s Python, each file
//! pinned to its URL and SHA-256. Both languages share one directory:
//! `$ROOMKIT_MODELS_DIR`, else `$XDG_CACHE_HOME/roomkit/models`, else
//! `~/.cache/roomkit/models`.
//!
//! Only [`download_local_model`] uses the network. The `roomkit-local-models`
//! program lists, downloads and locates the models from a terminal.

#![forbid(unsafe_code)]

mod install;

pub use install::download_local_model;

use serde::Deserialize;
use serde_json::{Map, Value};
use std::{
    collections::BTreeMap,
    env,
    path::{Path, PathBuf},
    sync::LazyLock,
};

/// The variable that names the models directory.
pub const MODELS_DIR_ENV: &str = "ROOMKIT_MODELS_DIR";

/// What each kind of model is for.
pub const KINDS: [&str; 7] = [
    "sherpa-onnx-stt",
    "sherpa-onnx-tts",
    "sherpa-onnx-vad",
    "sherpa-onnx-denoiser",
    "smart-turn",
    "nearfield-denoiser",
    "tinyasr",
];

/// Why a model could not be found or downloaded.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum LocalModelError {
    /// No model has that name or that kind, or a model is not described correctly.
    #[error("{0}")]
    Invalid(String),
    /// The model, or the current version of its files, is not in the directory.
    #[error(
        "local model {name:?} is not downloaded in {}. Download it once, while online: \
         roomkit-local-models download {name}", models_dir.display()
    )]
    NotDownloaded {
        /// The model that was asked for.
        name: String,
        /// Where it was looked for.
        models_dir: PathBuf,
    },
    /// A file could not be fetched or installed, or did not match its SHA-256.
    #[error("{0}")]
    Download(String),
    /// Neither the variables nor the system name a home directory.
    #[error("set {MODELS_DIR_ENV} to the directory of the local models")]
    NoModelsDir,
}

/// One file of a local model, pinned to its content.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(try_from = "PinnedFile")]
pub struct ModelFile {
    url: String,
    sha256: String,
}

#[derive(Deserialize)]
struct PinnedFile {
    url: String,
    sha256: String,
}
impl TryFrom<PinnedFile> for ModelFile {
    type Error = LocalModelError;
    fn try_from(file: PinnedFile) -> Result<Self, LocalModelError> {
        Self::new(file.url, file.sha256)
    }
}

impl ModelFile {
    /// The file at `url`, whose content has this SHA-256 in lowercase hex. A file
    /// whose name ends in `.tar.bz2` is extracted into the model's directory, and one
    /// that ends in `.gz` is decompressed there.
    ///
    /// # Errors
    /// The URL is not `https`, names no file, or the SHA-256 is not one.
    pub fn new(url: impl Into<String>, sha256: impl Into<String>) -> Result<Self, LocalModelError> {
        let file = Self {
            url: url.into(),
            sha256: sha256.into(),
        };
        let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
        if !file.url.starts_with("https://") {
            let message = format!("a model file is downloaded over https only: {}", file.url);
            return Err(LocalModelError::Invalid(message));
        }
        if matches!(file.name(), "" | "." | "..") || file.name().contains('\\') {
            let message = format!("the URL names no file: {}", file.url);
            return Err(LocalModelError::Invalid(message));
        }
        if file.sha256.len() != 64 || !file.sha256.bytes().all(hex) {
            let message = format!("not a lowercase hex SHA-256: {:?}", file.sha256);
            return Err(LocalModelError::Invalid(message));
        }
        Ok(file)
    }
    /// Where the file is downloaded from.
    pub fn url(&self) -> &str {
        &self.url
    }
    /// The SHA-256 of its content.
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
    /// The file's name, the last segment of its URL.
    pub fn name(&self) -> &str {
        let path = self.url.split(['?', '#']).next().unwrap_or_default();
        path.rsplit('/').next().unwrap_or_default()
    }
    fn is_archive(&self) -> bool {
        self.name().ends_with(".tar.bz2")
    }
    /// The name of the file once decompressed, for one that is compressed alone.
    fn decompressed(&self) -> Option<&str> {
        self.name()
            .strip_suffix(".gz")
            .filter(|name| !name.is_empty())
    }
}

/// A model that is downloaded once, then runs with no network.
#[derive(Clone, Debug, Deserialize)]
pub struct LocalModel {
    /// The name the model is downloaded and configured by.
    pub name: String,
    /// What the model is for, one of [`KINDS`].
    pub kind: String,
    /// What the model does, its language and its size, in one line.
    pub description: String,
    /// The size of the download in megabytes, rounded.
    pub size_mb: u32,
    /// The files to download.
    pub files: Vec<ModelFile>,
    /// A configuration field and the path of its file inside the model's
    /// directory. A comma joins the paths of a field that takes several.
    pub paths: BTreeMap<String, String>,
    /// The other configuration fields this model needs.
    #[serde(default)]
    pub settings: Map<String, Value>,
    /// The names of a synthesizer's voices, in the order of their ids.
    #[serde(default)]
    pub voices: Vec<String>,
}

/// What a provider is configured with to run a downloaded model.
#[derive(Clone, Debug)]
pub struct LocalModelConfig {
    /// The directory that holds the model's files, for a provider that takes one.
    pub directory: PathBuf,
    /// A configuration field and its file. A field that takes several has several.
    pub paths: BTreeMap<String, Vec<PathBuf>>,
    /// The other configuration fields this model needs.
    pub settings: Map<String, Value>,
    /// The names of a synthesizer's voices, in the order of their ids.
    pub voice_names: Vec<String>,
}

#[derive(Deserialize)]
struct Catalogue {
    models: Vec<LocalModel>,
}

static LOCAL_MODELS: LazyLock<Result<Vec<LocalModel>, String>> = LazyLock::new(|| {
    let mut models = Vec::new();
    for catalogue in [
        // Generated from RoomKit's Python.
        include_str!("../catalog/models.json"),
        // Models only the Rust providers run, kept by hand.
        include_str!("../catalog/native.json"),
    ] {
        let catalogue: Catalogue = serde_json::from_str(catalogue)
            .map_err(|error| format!("the catalogue of local models does not read: {error}"))?;
        models.extend(catalogue.models);
    }
    Ok(models)
});

/// `$ROOMKIT_MODELS_DIR`, else `roomkit/models` in the user's cache directory.
///
/// # Errors
/// The variable is not set and the user has no home directory.
pub fn default_models_dir() -> Result<PathBuf, LocalModelError> {
    models_dir_of(|name| env::var_os(name).map(PathBuf::from), env::home_dir())
}

fn models_dir_of(
    variable: impl Fn(&str) -> Option<PathBuf>,
    home: Option<PathBuf>,
) -> Result<PathBuf, LocalModelError> {
    // An empty variable is as good as none, as in Python.
    let set = |name| variable(name).filter(|path| !path.as_os_str().is_empty());
    if let Some(directory) = set(MODELS_DIR_ENV) {
        return Ok(directory);
    }
    set("XDG_CACHE_HOME")
        .or_else(|| home.map(|home| home.join(".cache")))
        .map(|cache| cache.join("roomkit").join("models"))
        .ok_or(LocalModelError::NoModelsDir)
}

/// The known local models, or those of one of the [`KINDS`].
///
/// # Errors
/// No model is of that kind.
pub fn list_local_models(kind: Option<&str>) -> Result<Vec<&'static LocalModel>, LocalModelError> {
    if let Some(kind) = kind.filter(|kind| !KINDS.contains(kind)) {
        let message = format!(
            "unknown local model kind {kind:?}; expected one of {}",
            KINDS.join(", ")
        );
        return Err(LocalModelError::Invalid(message));
    }
    let models = LOCAL_MODELS.as_ref();
    let models = models.map_err(|error| LocalModelError::Invalid(error.clone()))?;
    let wanted = |model: &&LocalModel| kind.is_none_or(|kind| model.kind == kind);
    Ok(models.iter().filter(wanted).collect())
}

/// The local model called `name`, which must be of `kind` when one is given.
///
/// # Errors
/// No model has that name and kind. The message lists the names that would fit.
pub fn find_local_model(
    name: &str,
    kind: Option<&str>,
) -> Result<&'static LocalModel, LocalModelError> {
    let models = list_local_models(kind)?;
    if let Some(model) = models.iter().find(|model| model.name == name) {
        return Ok(model);
    }
    let names: Vec<_> = models.iter().map(|model| model.name.as_str()).collect();
    let message = format!(
        "unknown {} model {name:?}; known: {}",
        kind.unwrap_or("local"),
        names.join(", ")
    );
    Err(LocalModelError::Invalid(message))
}

/// Whether the model's current files are in `models_dir`, the default one when
/// none is given.
///
/// # Errors
/// There is no default directory.
pub fn is_downloaded(
    model: &LocalModel,
    models_dir: Option<&Path>,
) -> Result<bool, LocalModelError> {
    Ok(install::is_installed(
        &models_root(models_dir)?.join(&model.name),
        model,
    ))
}

/// The directory of a downloaded model. It never uses the network.
///
/// # Errors
/// The model is not downloaded, or an older version of its files is.
pub fn local_model_dir(
    model: &LocalModel,
    models_dir: Option<&Path>,
) -> Result<PathBuf, LocalModelError> {
    let root = models_root(models_dir)?;
    let target = root.join(&model.name);
    if install::is_installed(&target, model) {
        return Ok(target);
    }
    Err(LocalModelError::NotDownloaded {
        name: model.name.clone(),
        models_dir: root,
    })
}

/// What to configure a provider with to run the downloaded model called `name`.
///
/// # Errors
/// No model of that kind has that name, or it is not downloaded.
pub fn local_model_config(
    name: &str,
    kind: &str,
    models_dir: Option<&Path>,
) -> Result<LocalModelConfig, LocalModelError> {
    let model = find_local_model(name, Some(kind))?;
    let root = local_model_dir(model, models_dir)?;
    let paths: BTreeMap<_, Vec<_>> = model
        .paths
        .iter()
        .map(|(field, value)| {
            let files = value.split(',').map(|part| root.join(part)).collect();
            (field.clone(), files)
        })
        .collect();
    let directory = paths.values().flatten().next().and_then(|p| p.parent());
    Ok(LocalModelConfig {
        directory: directory.unwrap_or(&root).to_owned(),
        paths,
        settings: model.settings.clone(),
        voice_names: model.voices.clone(),
    })
}

impl LocalModelConfig {
    /// The file of a field that takes one.
    ///
    /// # Errors
    /// The model has no such field.
    pub fn path(&self, field: &str) -> Result<&Path, LocalModelError> {
        let path = self.paths.get(field).and_then(|files| files.first());
        path.map(PathBuf::as_path)
            .ok_or_else(|| LocalModelError::Invalid(format!("the model has no {field:?} file")))
    }
}

fn models_root(models_dir: Option<&Path>) -> Result<PathBuf, LocalModelError> {
    models_dir.map_or_else(default_models_dir, |directory| Ok(directory.to_owned()))
}

#[cfg(test)]
mod tests;

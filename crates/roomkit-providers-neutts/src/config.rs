//! Find Neuphonic's library, the model files and the voices on this machine.
use roomkit::{ChannelError, voice::VoiceInfo};
use roomkit_providers_speech::hub_snapshot;
use serde::Deserialize;
use std::{
    env::consts::{DLL_PREFIX, DLL_SUFFIX},
    ffi::c_int,
    fs,
    num::NonZeroU16,
    path::{Path, PathBuf},
};

const REPOSITORY: &str = "neuphonic/neutts-mini-1";
const REVISION: &str = "0d00c58515ae2063ef41a9781a64005a0bab6ed0";
const BACKBONE: &str = "neutts-backbone-q8_0.gguf";
const DECODER: &str = "neutts-decoder-q8_0.gguf";
const LANGUAGES: [&str; 9] = ["en", "fr", "de", "es", "pt", "it", "ko", "zh", "ja"];

// The package's voices.json has no gender. VOICES.md gives it for these.
const FEMALE: [&str; 11] = [
    "amelia", "beatriz", "camille", "carmen", "chloe", "giulia", "haruka", "lena", "lucia", "mei",
    "minji",
];
const MALE: [&str; 11] = [
    "diego", "felix", "hao", "jonas", "junho", "kenji", "louis", "marco", "oscar", "rafael", "wei",
];

/// How Apple's Neural Engine is used, where the machine and the model files allow it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NeuralEngine {
    /// Speak on the CPU until its models are loaded.
    #[default]
    Background,
    /// Load its models during warmup.
    Wait,
    /// Use the CPU only.
    Off,
}

/// Local files and defaults of a `NeuTTS` Mini synthesizer.
#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NeuTtsConfig {
    /// Folder of the installed `neutts` Python package, or a libneutts built
    /// from its source with the folder `neutts-data` beside it. This code runs
    /// in the process: name a copy you trust.
    pub library: PathBuf,
    /// Folder of the model files. Defaults to the Hugging Face cache.
    pub model: Option<PathBuf>,
    /// Language of the text, e.g. `fr`, `en` or `en-GB`.
    pub language: String,
    /// Default voice. Leave unset for the first one of the language.
    pub voice: Option<String>,
    /// Folder of your own voices, laid out as the package's `voices`: the
    /// `.mtv` files and a `voices.json` with their languages and transcripts.
    pub voices: Option<PathBuf>,
    /// Use of the Neural Engine on Apple silicon.
    pub neural_engine: NeuralEngine,
    /// CPU threads. Leave unset for the library's choice.
    pub threads: Option<NonZeroU16>,
    /// Fix the sampling seed. Leave unset to draw one for each passage.
    pub seed: Option<u64>,
}

impl Default for NeuTtsConfig {
    fn default() -> Self {
        Self {
            library: PathBuf::new(),
            model: None,
            language: "en".into(),
            voice: None,
            voices: None,
            neural_engine: NeuralEngine::default(),
            threads: None,
            seed: None,
        }
    }
}

/// What the library opens.
pub(crate) struct Files {
    pub(crate) library: PathBuf,
    pub(crate) data: PathBuf,
    pub(crate) backbone: PathBuf,
    pub(crate) decoder: PathBuf,
    pub(crate) threads: c_int,
    pub(crate) neural_engine: c_int,
}

/// A selected voice.
pub(crate) struct Speaker {
    pub(crate) name: String,
    pub(crate) file: PathBuf,
    pub(crate) transcript: String,
    pub(crate) language: String,
    /// Known for the package's voices.
    gender: Option<&'static str>,
}

/// An entry of `voices.json`, under the name of its `.mtv` file.
#[derive(Deserialize)]
struct Recording {
    language: String,
    transcript: String,
}

impl NeuTtsConfig {
    /// Select the library and the language of the text.
    pub fn new(library: impl Into<PathBuf>, language: impl Into<String>) -> Self {
        Self {
            library: library.into(),
            language: language.into(),
            ..Self::default()
        }
    }

    pub(crate) fn validate(&self) -> Result<(), ChannelError> {
        if LANGUAGES.contains(&base(&self.language).as_str()) {
            Ok(())
        } else {
            Err(format!("NeuTTS Mini does not speak '{}'", self.language).into())
        }
    }

    /// The library file, and the folder its data and voices are in.
    fn library(&self) -> Result<(PathBuf, &Path), ChannelError> {
        let source = self.library.as_path();
        if source.as_os_str().is_empty() {
            return Err("set library to the folder of the installed neutts package".into());
        }
        let (file, folder) = if source.is_dir() {
            let name = format!("{DLL_PREFIX}neutts{DLL_SUFFIX}");
            (source.join(name), source)
        } else {
            (source.into(), source.parent().unwrap_or(Path::new("")))
        };
        if !file.is_file() {
            return Err(format!("no NeuTTS library at {}", file.display()).into());
        }
        // A bare name would be searched for on the system's library path.
        Ok((file.canonicalize()?, folder))
    }

    pub(crate) fn files(&self) -> Result<Files, ChannelError> {
        let (library, folder) = self.library()?;
        let model = match &self.model {
            Some(folder) => folder.clone(),
            None => hub_snapshot(REPOSITORY, REVISION)
                .ok_or("set HF_HUB_CACHE or pass a NeuTTS model folder")?,
        };
        let backbone = model.join(BACKBONE);
        let decoder = model.join(DECODER);
        if let Some(missing) = [&backbone, &decoder].into_iter().find(|f| !f.is_file()) {
            return Err(format!(
                "missing {}. Accept the terms of {REPOSITORY} on Hugging Face and download \
                 revision {REVISION}, or pass a local model folder",
                missing.display()
            )
            .into());
        }
        Ok(Files {
            library,
            data: folder.join("neutts-data"),
            backbone,
            decoder,
            threads: self.threads.map_or(0, |n| n.get().into()),
            neural_engine: match self.neural_engine {
                NeuralEngine::Background => 0,
                NeuralEngine::Wait => 1,
                NeuralEngine::Off => 2,
            },
        })
    }

    /// The package's voices in its order, then the host's. One of the host's
    /// takes the place of the package's of the same name.
    fn speakers(&self) -> Result<Vec<Speaker>, ChannelError> {
        let own = self.voices.as_deref().map_or(Ok(Vec::new()), recordings)?;
        let package = self.library()?.1.join("voices");
        // A library built from source comes without voices.
        let mut speakers = if package.is_dir() {
            recordings(&package)?
        } else {
            Vec::new()
        };
        speakers.retain(|speaker| own.iter().all(|o| o.name != speaker.name));
        for speaker in &mut speakers {
            speaker.gender = gender(&speaker.name);
        }
        speakers.extend(own);
        Ok(speakers)
    }

    pub(crate) fn speaker(&self, requested: Option<&str>) -> Result<Speaker, ChannelError> {
        let name = requested
            .or(self.voice.as_deref())
            .filter(|v| !v.is_empty());
        let wanted = base(&self.language);
        self.speakers()?
            .into_iter()
            .find(|speaker| match name {
                Some(name) => speaker.name == name,
                None => base(&speaker.language) == wanted,
            })
            .ok_or_else(|| match name {
                Some(name) => format!("unknown NeuTTS voice '{name}'").into(),
                None => format!("no NeuTTS voice for '{}'", self.language).into(),
            })
    }

    pub(crate) fn catalog(&self) -> Result<Vec<VoiceInfo>, ChannelError> {
        let info = |speaker: Speaker| VoiceInfo {
            name: Some(speaker.name.clone()),
            language: Some(speaker.language),
            gender: speaker.gender.map(str::to_owned),
            ..VoiceInfo::new(speaker.name)
        };
        Ok(self.speakers()?.into_iter().map(info).collect())
    }
}

fn gender(name: &str) -> Option<&'static str> {
    if FEMALE.contains(&name) {
        Some("female")
    } else {
        MALE.contains(&name).then_some("male")
    }
}

fn recordings(folder: &Path) -> Result<Vec<Speaker>, ChannelError> {
    let list = folder.join("voices.json");
    let read = fs::read(&list).map_err(|e| format!("cannot read {}: {e}", list.display()))?;
    serde_json::from_slice::<serde_json::Map<_, _>>(&read)?
        .into_iter()
        .map(|(name, value)| {
            let Recording {
                language,
                transcript,
            } = serde_json::from_value(value)?;
            Ok(Speaker {
                file: folder.join(format!("{name}.mtv")),
                name,
                transcript,
                language,
                gender: None,
            })
        })
        .collect()
}

/// The language of a tag, without its region.
pub(crate) fn base(tag: &str) -> String {
    tag.split(['-', '_'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
}

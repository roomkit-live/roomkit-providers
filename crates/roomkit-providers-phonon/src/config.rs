//! Resolve the same local snapshots as RoomKit Assistant, without Hub I/O.
use ptts::{
    checkpoint::{Checkpoint, ResolveOptions},
    preprocess::Normalize,
    synth::{DeviceKind, Quant, Synth},
    voice_catalog::VoiceCatalog,
};
use roomkit::{ChannelError, voice::VoiceInfo};
use serde::Deserialize;
use std::{collections::BTreeMap, env, path::PathBuf};

// Published snapshot IDs also work when the downloader didn't write refs/main.
const MODELS: &[(&str, &str)] = &[
    ("phonon-40m-fr", "313e09abe39ebe470160d58b6e9adfd59a0f3e6a"),
    (
        "phonon-13.3m-en",
        "69ad221909af44d07c33103d381fa853b632d3d7",
    ),
    ("phonon-6.8m-en", "eaeeb489e98d5e6f22cff7cfd5c6d47ca3589b7f"),
    (
        "phonon-4.5m-en-9voices",
        "36894c6cb669fb9ee6cd6c733a019f0263dd7962",
    ),
    ("phonon-31m-en", "92741c5b07d085ff840e26fea8ce43110b87852f"),
];

// The 4.5M checkpoint contains IDs only. Its nine speakers need no catalog.
const EMBEDDED: &[(&str, &str)] = &[
    ("Tilly", "4rdlkbxRv4m3UQTW.ba7a5a45@300"),
    ("Reuben", "CF0NgaMwHMMrHZn0.ba7a5a45@300"),
    ("Sterling", "6MFfc37kq0sBjBjy.ba7a5a45@300"),
    ("Russell", "_6Aslh2DxfmnRLmP.ba7a5a45@300"),
    ("Toby", "dME3IWyZBvmh1n1q.ba7a5a45@300"),
    ("Harper", "4SZHfMpw-p46Ywgs.ba7a5a45@300"),
    ("Marlowe", "Bla6SbVMczYnOhfK.ba7a5a45@300"),
    ("Brooklyn", "D6COLz20Hw7uh3UK.ba7a5a45@300"),
    ("Freya", "GgfEkEJtxZR7gnpy.ba7a5a45@300"),
];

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

fn snapshot(name: &str, revision: &str) -> Option<PathBuf> {
    Some(
        hub()?
            .join(format!("models--gradium--{name}"))
            .join("snapshots")
            .join(revision),
    )
}

fn directory(source: &str) -> Result<PathBuf, ChannelError> {
    let key = source.strip_prefix("hf://gradium/").unwrap_or(source);
    let key = if key == "phonon-13m-en" {
        "phonon-13.3m-en"
    } else {
        key
    };
    for &(name, rev) in MODELS {
        if name == key || key.strip_prefix(name).and_then(|s| s.strip_prefix('@')) == Some(rev) {
            let path = snapshot(name, rev).ok_or("set HF_HUB_CACHE or pass a Phonon directory")?;
            if !path.is_dir() {
                return Err(format!("missing cached gradium/{name} at {}. Download it in RoomKit Assistant or pass a local model directory", path.display()).into());
            }
            return Ok(path);
        }
    }
    if source.starts_with("hf://") || source.trim().is_empty() {
        return Err("expected a local Phonon directory or a supported cached Gradium model".into());
    }
    Ok(source.into())
}

/// Local Phonon weights and defaults for a CPU synthesizer.
#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PhononTtsConfig {
    /// Local checkpoint directory or cached model name. Defaults to Phonon 31M English.
    pub model: Option<String>,
    /// Text normalization language, e.g. `fr`, `en`, or `none`.
    pub language: String,
    /// Default name or voice ID. Leave unset to use the checkpoint's voice.
    pub voice: Option<String>,
    /// Named Studio voice files in safetensors format.
    pub voices: BTreeMap<String, PathBuf>,
    /// Local voices.jsonl file or directory. Defaults to the cached Gradium catalog.
    pub catalog: Option<PathBuf>,
    /// `q8` (default) or `None` for full precision.
    pub quant: Option<String>,
    /// Override the model's sampling temperature.
    pub temperature: Option<f32>,
    /// Optional duration adjustment. Negative values speed up the voice.
    pub duration_delta: Option<f32>,
}

impl Default for PhononTtsConfig {
    fn default() -> Self {
        Self {
            model: None,
            language: "en".into(),
            voice: None,
            voices: BTreeMap::new(),
            catalog: None,
            quant: Some("q8".into()),
            temperature: None,
            duration_delta: None,
        }
    }
}

impl PhononTtsConfig {
    /// Select local weights and the normalization language for their text.
    pub fn new(model: impl Into<String>, language: impl Into<String>) -> Self {
        Self {
            model: Some(model.into()),
            language: language.into(),
            ..Self::default()
        }
    }

    fn quantization(&self) -> Result<Quant, ChannelError> {
        match self.quant.as_deref() {
            Some("q8" | "q8_0") => Ok(Quant::Q80),
            None | Some("f32") => Ok(Quant::F32),
            _ => Err("Phonon quant must be q8 or f32".into()),
        }
    }

    pub(super) fn validate(&self) -> Result<(), ChannelError> {
        self.language.parse::<Normalize>()?;
        self.quantization()?;
        if self.temperature.is_some_and(|v| !v.is_finite() || v < 0.)
            || self.duration_delta.is_some_and(|v| !v.is_finite())
        {
            return Err("invalid Phonon temperature or duration adjustment".into());
        }
        if self.voices.keys().any(|key| key.trim().is_empty()) {
            return Err("a Phonon voice needs a name".into());
        }
        Ok(())
    }

    pub(super) fn load(&self) -> Result<Model, ChannelError> {
        let path = directory(self.model.as_deref().unwrap_or("phonon-31m-en"))?;
        let checkpoint = Checkpoint::resolve(
            path,
            ResolveOptions {
                quant: self.quantization()?,
                weights: None,
            },
        )?;
        let mut builder = checkpoint
            .builder(self.language.parse::<Normalize>()?)
            .device(DeviceKind::Cpu);
        if let Some(delta) = self.duration_delta {
            builder = builder.condition("duration_delta", delta.to_string());
        }
        if let Some(t) = self.temperature {
            builder = builder.temperature(t);
        }
        let mut synth = builder.build()?;
        if synth.sample_rate() != super::SAMPLE_RATE {
            return Err("Phonon requires a 24 kHz checkpoint".into());
        }
        checkpoint.register_voices(&mut synth);
        for (name, file) in &self.voices {
            synth.add_voice_file(name, file)?;
        }
        let catalog = if checkpoint.config.closed_voices() {
            None
        } else {
            self.catalog
                .clone()
                .or_else(|| {
                    let (_, revision) =
                        ptts::voice_catalog::DEFAULT_VOICE_CATALOG.split_once('@')?;
                    let path = snapshot("phonon-voices", revision)?.join("voices.jsonl");
                    path.is_file().then_some(path)
                })
                .map(|path| {
                    VoiceCatalog::new(path.to_str().ok_or("expected a UTF-8 voice catalog path")?)
                        .map_err(ChannelError::from)
                })
                .transpose()?
        };
        let mut model = Model { synth, catalog };
        model.resolve(self.voice.as_deref())?;
        Ok(model)
    }
}

pub(super) struct Model {
    pub(super) synth: Synth,
    catalog: Option<VoiceCatalog>,
}

impl Model {
    pub(super) fn resolve(&mut self, voice: Option<&str>) -> Result<Option<String>, ChannelError> {
        let Some(query) = voice.filter(|v| !v.is_empty()) else {
            return Ok(None);
        };
        let known = self.synth.voices();
        if let Some(id) = known.iter().find(|id| id.eq_ignore_ascii_case(query)) {
            return Ok(Some(id.clone()));
        }
        if let Some((_, id)) = EMBEDDED
            .iter()
            .find(|(name, id)| name.eq_ignore_ascii_case(query) && known.iter().any(|v| v == id))
        {
            return Ok(Some((*id).to_owned()));
        }
        if let Some(catalog) = &self.catalog {
            let name = catalog.register(&mut self.synth, query)?;
            if self.synth.voices().contains(&name) {
                return Ok(Some(name));
            }
        }
        Err(format!("unknown local Phonon voice '{query}'. Use a built-in voice, a cached catalog voice or a Studio file").into())
    }

    pub(super) fn voices(&self) -> Result<Vec<VoiceInfo>, ChannelError> {
        let mut voices = Vec::new();
        if let Some(catalog) = &self.catalog {
            for entry in catalog.voices()? {
                if catalog.fetch(entry)?.is_file() {
                    voices.push(VoiceInfo {
                        name: Some(entry.name.clone()),
                        language: entry.language.clone(),
                        description: entry.description.clone(),
                        ..VoiceInfo::new(entry.voice_id.as_ref().unwrap_or(&entry.name))
                    });
                }
            }
        }
        for id in self.synth.voices() {
            if voices.iter().any(|v| v.name.as_ref() == Some(&id)) {
                continue;
            }
            let name = EMBEDDED
                .iter()
                .find(|(_, key)| *key == id)
                .map_or(id.as_str(), |(n, _)| *n);
            voices.push(VoiceInfo {
                name: Some(name.to_owned()),
                language: self.synth.languages().first().cloned(),
                ..VoiceInfo::new(id)
            });
        }
        Ok(voices)
    }
}

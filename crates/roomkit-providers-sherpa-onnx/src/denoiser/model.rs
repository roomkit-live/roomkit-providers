//! Verified native streaming denoiser presets.
use super::reference::Reference;
use crate::model_file::verified;
use roomkit::ChannelError;
use sherpa_onnx::{
    OfflineSpeechDenoiserVoxLockModelConfig, OnlineSpeechDenoiser, OnlineSpeechDenoiserConfig,
};
use std::path::Path;

const DPDFNET2: &str = "ce35d6025fc71df0ef10d1540e1b7916837bbfe5f6896deb744508d2cad487a9";
const VOXLOCK_ENROLL: &str = "850ed19ec52ff80421e4746b0028647f36ffba4997ab776b5180c49bd948f41e";
const VOXLOCK_CHUNK: &str = "2d1716a0df324188ec43e134ec72ba22d8ae13a7f2ce3a976a81113db844a65a";

pub(crate) enum Model {
    DpdfNet2(String),
    VoxLock {
        enroll_model: String,
        chunk_model: String,
        reference: Option<Reference>,
    },
}

impl Model {
    pub(super) fn dpdfnet2(path: &Path) -> Result<Self, ChannelError> {
        let path = verified(path, DPDFNET2).map_err(|e| {
            format!("expected the dpdfnet2.onnx file from the RoomKit model catalog: {e}")
        })?;
        Ok(Self::DpdfNet2(path))
    }

    pub(super) fn voxlock(dir: &Path, reference: Option<&Path>) -> Result<Self, ChannelError> {
        let enroll_model = verified(&dir.join("voxlock_enroll.onnx"), VOXLOCK_ENROLL)?;
        let chunk_model = verified(&dir.join("voxlock_chunk_int8.onnx"), VOXLOCK_CHUNK)?;
        Ok(Self::VoxLock {
            enroll_model,
            chunk_model,
            reference: reference.map(Reference::read).transpose()?,
        })
    }

    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::DpdfNet2(_) => "DPDFNet2",
            Self::VoxLock { .. } => "VoxLock",
        }
    }

    pub(crate) fn open(&self) -> Result<OnlineSpeechDenoiser, ChannelError> {
        let mut config = OnlineSpeechDenoiserConfig::default();
        let native = match self {
            Self::DpdfNet2(path) => {
                config.model.dpdfnet.model = Some(path.clone());
                OnlineSpeechDenoiser::create(&config)
            }
            Self::VoxLock {
                enroll_model,
                chunk_model,
                reference,
            } => {
                let sample = reference.as_ref().map(Reference::wav).transpose()?;
                config.model.num_threads = 2;
                config.model.voxlock = OfflineSpeechDenoiserVoxLockModelConfig {
                    enroll_model: Some(enroll_model.clone()),
                    chunk_model: Some(chunk_model.clone()),
                    voice_sample: sample
                        .as_ref()
                        .map(|wav| wav.path().to_string_lossy().into_owned()),
                };
                OnlineSpeechDenoiser::create(&config)
            }
        };
        native.ok_or_else(|| format!("could not load {}", self.name()).into())
    }
}

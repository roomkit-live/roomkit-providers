//! The two published Nearfield exports, checked before they reach the native runtime.
use crate::frames;
use ort::session::Session;
use roomkit::ChannelError;
use sha2::{Digest, Sha256};
use std::{fmt::Write, fs, path::Path};

const FAST: &str = "9dc6dfd7ad45b22b20a5de58bb56bcd3865faabc2afc8b6c3ef8a2d6833c293d";
const BEST: &str = "ce966bc8c050c7a6cbbdab4b2fc831b4e19df259ea8a6bc1d2c0cf90e3c2053f";

pub(crate) struct Model {
    pub(crate) name: &'static str,
    /// Frames the network hears before it finishes one.
    pub(crate) lookahead: usize,
    weights: Vec<u8>,
}

impl Model {
    pub(crate) fn fast(path: &Path) -> Result<Self, ChannelError> {
        Self::read(path, "nearfield-v2.3.1.onnx", FAST, 2)
    }

    pub(crate) fn best(path: &Path) -> Result<Self, ChannelError> {
        Self::read(path, "nearfield-v2.3-best.onnx", BEST, 6)
    }

    fn read(
        path: &Path,
        name: &'static str,
        sha256: &str,
        lookahead: usize,
    ) -> Result<Self, ChannelError> {
        let weights = fs::read(path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
        let mut actual = String::with_capacity(64);
        for byte in Sha256::digest(&weights) {
            write!(actual, "{byte:02x}")?;
        }
        if actual != sha256 {
            return Err(format!(
                "expected {name} from the RoomKit model catalog: SHA-256 mismatch for {}",
                path.display()
            )
            .into());
        }
        Ok(Self {
            name,
            lookahead,
            weights,
        })
    }

    pub(crate) fn delay_ms(&self) -> u32 {
        // 16 samples per millisecond. Both models stay under a tenth of a second.
        u32::try_from(frames::delay(self.lookahead) / 16).unwrap_or(u32::MAX)
    }

    pub(crate) fn open(&self) -> Result<Session, ChannelError> {
        let environment = roomkit_providers_ort::environment()?;
        Ok(Session::builder(&environment)?
            .with_intra_threads(1)
            .map_err(|e| e.to_string())?
            .with_inter_threads(1)
            .map_err(|e| e.to_string())?
            .commit_from_memory(&self.weights)?)
    }
}

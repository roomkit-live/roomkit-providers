//! Verify a local ONNX export before handing its path to native code.
use roomkit::ChannelError;
use sha2::{Digest, Sha256};
use std::{fmt::Write, fs::File, io::Read, path::Path};

pub(crate) fn verified(file: &Path, sha256: &str) -> Result<String, ChannelError> {
    let path = file
        .canonicalize()
        .map_err(|e| format!("cannot open {}: {e}", file.display()))?;
    let mut file = File::open(&path)?;
    let mut digest = Sha256::new();
    let mut buf = [0; 8192];
    loop {
        let count = file.read(&mut buf)?;
        if count == 0 {
            break;
        }
        digest.update(buf.get(..count).ok_or("invalid model read size")?);
    }
    let mut actual = String::with_capacity(64);
    for byte in digest.finalize() {
        write!(actual, "{byte:02x}")?;
    }
    if !actual.eq_ignore_ascii_case(sha256) {
        return Err(format!("SHA-256 mismatch for {}", path.display()).into());
    }
    path.into_os_string()
        .into_string()
        .map_err(|_| "sherpa-onnx needs a UTF-8 model path".into())
}

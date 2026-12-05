"""Install one of the French voice example's verified model exports."""
import argparse
import hashlib
import os
from pathlib import Path
import shutil
import tarfile
import tempfile
import urllib.request

MODELS = {
    "kokoro": (
        "kokoro-int8-multi-lang-v1_0",
        "https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models/kokoro-int8-multi-lang-v1_0.tar.bz2",
        "72c347230107ef8a31098ec4d468a605244beef5f1ed00db97efa13518800653",
        "model.int8.onnx",
    ),
    "pocket": (
        "pocket-french-int8",
        "https://huggingface.co/Duf-1/pocket-tts-sherpa-onnx/resolve/"
        "d92afeb9a95280981a81ab4af17f5fd665312419/pocket-french-int8.tar.bz2",
        "e8ade9d1043dfec6e5d0e85770171cf5363d2def53196e9c19dbb1624095f9ef",
        "pocket.json",
    ),
}


def install(model: str, root: Path) -> Path:
    name, url, digest, entry = MODELS[model]
    target = root / name
    if (target / name / entry).is_file():
        return target / name
    root.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=root) as tmp:
        archive = Path(tmp) / "archive"
        with urllib.request.urlopen(url, timeout=120) as response, archive.open("wb") as f:
            shutil.copyfileobj(response, f)
        with archive.open("rb") as f:
            if hashlib.file_digest(f, "sha256").hexdigest() != digest:
                raise ValueError(f"SHA-256 mismatch for {name}")
        staging = Path(tmp) / "model"
        with tarfile.open(archive, "r:bz2") as f:
            f.extractall(staging, filter="data")
        if not (staging / name / entry).is_file():
            raise ValueError(f"unexpected layout for {name}")
        try:
            staging.rename(target)
        except OSError:
            if not (target / name / entry).is_file():
                raise
    return target / name


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("model", choices=MODELS)
    cache = Path(os.environ.get("XDG_CACHE_HOME", Path.home() / ".cache"))
    models = Path(os.environ.get("ROOMKIT_MODELS_DIR", cache / "roomkit/models"))
    print(install(parser.parse_args().model, models))

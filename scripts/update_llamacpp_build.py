"""Update the default llama.cpp release manifest. See make update-llamacpp."""

from __future__ import annotations

import argparse
import json
import re
import urllib.request
from pathlib import Path
from tempfile import TemporaryDirectory

API = "https://api.github.com/repos/ggml-org/llama.cpp/releases"
TARGET = (
    Path(__file__).resolve().parent.parent / "crates/roomkit-providers-llamacpp/src/builds.json"
)

# variant → (regex over the asset name after "llama-<tag>-bin-", ships a CUDA runtime).
# CUDA assets carry the toolkit's minor version (12.8, 13.4…), which moves between
# builds: the regex keeps the major, the table records the exact file. A CUDA
# runtime archive has the same suffix as its build.
VARIANTS: dict[str, tuple[str, bool]] = {
    "linux-x64-cpu": (r"ubuntu-x64\.tar\.gz", False),
    "linux-x64-cuda-12": (r"ubuntu-cuda-12\.\d+-x64\.tar\.gz", True),
    "linux-x64-cuda-13": (r"ubuntu-cuda-13\.\d+-x64\.tar\.gz", True),
    "linux-x64-vulkan": (r"ubuntu-vulkan-x64\.tar\.gz", False),
    "linux-arm64-cpu": (r"ubuntu-arm64\.tar\.gz", False),
    "linux-arm64-cuda-13": (r"ubuntu-cuda-13\.\d+-arm64\.tar\.gz", True),
    "macos-arm64": (r"macos-arm64\.tar\.gz", False),
    "macos-x64": (r"macos-x64\.tar\.gz", False),
    "windows-x64-cpu": (r"win-cpu-x64\.zip", False),
    "windows-x64-cuda-12": (r"win-cuda-12\.\d+-x64\.zip", True),
    "windows-x64-cuda-13": (r"win-cuda-13\.\d+-x64\.zip", True),
    "windows-arm64-cpu": (r"win-cpu-arm64\.zip", False),
}

# Upstream shipped its last Intel Mac archive in b13171. A held variant keeps the
# archive and the build tag already recorded in the manifest.
HELD = {"macos-x64"}


def _get(url: str) -> dict:
    request = urllib.request.Request(url, headers={"Accept": "application/vnd.github+json"})
    with urllib.request.urlopen(request, timeout=30) as response:
        return json.load(response)


def _text(url: str) -> str:
    with urllib.request.urlopen(url, timeout=30) as response:
        return response.read(128).decode().strip()


def release(tag: str | None) -> dict:
    """Stable releases name the build carrying their assets in nightly-tag.txt."""
    if tag is not None and not re.fullmatch(r"b[0-9]+|v[0-9]+\.[0-9]+\.[0-9]+", tag):
        raise SystemExit("expected a numbered build or a stable release tag")
    result = _get(f"{API}/tags/{tag}" if tag else f"{API}/latest")
    name = result["tag_name"]
    if tag and name != tag:
        raise SystemExit(f"requested {tag}, received {name}")
    if re.fullmatch(r"b[0-9]+", name):
        return result
    if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", name) or not any(
        a["name"] == "nightly-tag.txt" for a in result["assets"]
    ):
        raise SystemExit(f"{name}: no stable release with a nightly-tag.txt asset")
    build = _text(f"https://github.com/ggml-org/llama.cpp/releases/download/{name}/nightly-tag.txt")
    if not re.fullmatch(r"b[0-9]+", build):
        raise SystemExit(f"{name}: invalid nightly build tag")
    return release(build)


def _pick(assets: dict[str, str], variant: str, pattern: str) -> tuple[str, str]:
    names = [n for n in assets if re.fullmatch(pattern, n)]
    if len(names) != 1:
        raise SystemExit(f"expected one archive for {variant}, found {names}")
    return names[0], assets[names[0]]


def manifest(build: dict, previous: dict) -> dict:
    """Require one archive per variant and its CUDA runtime. Carry held variants over."""
    tag = build["tag_name"]
    assets = {}
    for item in build["assets"]:
        name = item["name"]
        if name in assets:
            raise SystemExit(f"{tag}: duplicate archive {name}")
        assets[name] = item.get("digest") or ""
    variants = {}
    held = {}
    for variant, (pattern, cuda) in VARIANTS.items():
        if variant in HELD:
            variants[variant] = previous["variants"][variant]
            held[variant] = previous.get("held", {}).get(variant, previous["build"])
            continue
        prefix = f"llama-{tag}-bin-"
        archive = _pick(assets, f"{tag} {variant}", re.escape(prefix) + pattern)
        selected = [archive]
        if cuda:
            suffix = archive[0].removeprefix(prefix)
            # Linux runtimes carry the build tag. Windows runtimes omit it.
            runtime = rf"cudart-llama-(?:{re.escape(tag)}-)?bin-{re.escape(suffix)}"
            selected.append(_pick(assets, f"{tag} {variant} CUDA runtime", runtime))
        rows = []
        for name, digest in selected:
            if not re.fullmatch(r"sha256:[a-fA-F0-9]{64}", digest):
                raise SystemExit(f"{tag}: invalid SHA-256 for {name}")
            rows.append([name, digest.removeprefix("sha256:").lower()])
        variants[variant] = rows
    return {"build": tag, "variants": variants, "held": held}


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tag", nargs="?", help="release or build tag (default: latest stable)")
    previous = json.loads(TARGET.read_text(encoding="utf-8"))
    pins = manifest(release(parser.parse_args().tag), previous)
    with TemporaryDirectory(dir=TARGET.parent) as directory:
        staged = Path(directory) / TARGET.name
        staged.write_text(json.dumps(pins, indent=2) + "\n", encoding="utf-8")
        staged.chmod(TARGET.stat().st_mode)
        staged.replace(TARGET)
    print(f"Pinned {pins['build']} for {len(pins['variants'])} variants in {TARGET}")


if __name__ == "__main__":
    main()

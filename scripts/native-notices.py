#!/usr/bin/env python3
"""Write or check the third-party notices bundled with the native Python package.

License texts come from the locked Cargo registry sources, including license
files nested in a package, and from the notice of code a crate of the
repository ports from another project (`LICENSE-<project>` beside the crate);
no notice is fetched from the network. Run from any directory after a
dependency change:

    python scripts/native-notices.py write
"""

from __future__ import annotations

import argparse
import fnmatch
import json
import subprocess
import sys
import tomllib
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[1]
NOTICE_PREFIXES = ("license", "licence", "copying", "copyright", "notice")

MANIFEST = "bindings/python/Cargo.toml"
OUTPUT = "python/roomkit_providers/licenses/native_dependencies.txt"
# The licenses of the repository's own code, written first in the wheel's.
OWN_LICENSES = ("MIT", "Unicode-3.0")
TITLE = (
    "Third-party notices for the roomkit-providers native extension.\n\n"
    "License texts from locked dependency sources.\n"
)
# For packages with no notice file, keyed by a "name-version" glob: files of
# the package source that hold its license, or upstream copies kept in the
# repository (paths relative to its root).
CRATE_FILES: dict[str, tuple[str, ...]] = {
    # The license and copyright notices are kept in this file.
    "r-efi-*": ("AUTHORS",),
    # The package and its sibling share the same upstream revision.
    "shader-slang-sys-0.1.0": ("../LICENSE-MIT",),
    "winapi-*-pc-windows-gnu-*": ("../winapi-0.3.9/LICENSE-MIT",),
    # Upstream publishes its license declaration at the end of its README.
    "eventsource-stream-0.2.3": ("README.md",),
    # RoomKit's Rust core, taken from its repository: the license is at the
    # root of the workspace its crates are members of.
    "roomkit-0.5.0": ("../../LICENSE",),
    "roomkit-ai-0.5.0": ("../../LICENSE",),
    "roomkit-core-0.5.0": ("../../LICENSE",),
    "roomkit-realtime-0.5.0": ("../../LICENSE",),
    # Block's Buzz crates, taken from their repository: the license is at
    # the root of the workspace they are members of.
    "buzz-core-0.1.0": ("../../LICENSE",),
    "buzz-sdk-0.1.0": ("../../LICENSE",),
}
# Published without their license files; copied from the upstream repository
# at the release tag each crate is built from (jni-rs v0.22.4, jni-sys
# v0.4.1-macros, rustls-platform-verifier v/0.7.1; rust-bitcoin's
# bitcoin-consensus-encoding-1.3.0, bitcoin-internals-0.7.0, bitcoin-io-0.1.101
# and bitcoin_hashes-0.14.101, the same text at each), or at the commit its
# published crate names (twilight f3bf2325, the three crates of 0.18.0; nostr
# a86ce27c).
UPSTREAM = "bindings/python/licenses/upstream"
UPSTREAM_FILES: dict[str, tuple[str, ...]] = {
    "tiktoken-rs-0.12.1": (f"{UPSTREAM}/tiktoken-rs-72a5a80-LICENSE.txt",),
    "sonora-aec3-0.3.0": (f"{UPSTREAM}/sonora-1632d47-LICENSE.txt",),
    "opentelemetry-0.33.1": (f"{UPSTREAM}/opentelemetry-372ebbc-LICENSE.txt",),
    "opentelemetry_sdk-0.33.1": (f"{UPSTREAM}/opentelemetry-372ebbc-LICENSE.txt",),
    # From the source revisions recorded in the published crates.
    "asn1-rs-impl-0.2.0": (f"{UPSTREAM}/asn1-rs-a20e5f7-LICENSE-MIT.txt",),
    "base64-simd-0.8.0": (f"{UPSTREAM}/simd-d74c030-LICENSE.txt",),
    "vsimd-0.8.0": (f"{UPSTREAM}/simd-d74c030-LICENSE.txt",),
    "core-models-0.0.7": (f"{UPSTREAM}/libcrux-2433086-LICENSE.txt",),
    "crabgrind-0.4.0": (f"{UPSTREAM}/crabgrind-b9ad158-LICENSE.txt",),
    "diesel_attribute_parser-0.1.0": (f"{UPSTREAM}/diesel-f01af46-LICENSE-MIT.txt",),
    "dasp_frame-0.11.0": (f"{UPSTREAM}/dasp-221b810-LICENSE-MIT.txt",),
    "pulp-wasm-simd-flag-0.1.1": (f"{UPSTREAM}/pulp-5eb07fd-LICENSE-MIT.txt",),
    "xn-0.2.16": (f"{UPSTREAM}/xn-e26180d-LICENSE-MIT.txt",),
    "wasite-1.0.2": (f"{UPSTREAM}/wasite-3f7d6ad-LICENSE-MIT.txt",),
    "gloo-timers-0.4.1": (f"{UPSTREAM}/gloo-74e5ff6-LICENSE-MIT.txt",),
    "hax-lib-0.3.7": (f"{UPSTREAM}/hax-d8b5b3d-LICENSE.txt",),
    "hax-lib-macros-0.3.7": (f"{UPSTREAM}/hax-d8b5b3d-LICENSE.txt",),
    "hax-lib-macros-types-0.3.7": (f"{UPSTREAM}/hax-d8b5b3d-LICENSE.txt",),
    "libcrux-intrinsics-0.0.10": (f"{UPSTREAM}/libcrux-2433086-LICENSE.txt",),
    "libcrux-ml-kem-0.0.12": (f"{UPSTREAM}/libcrux-2433086-LICENSE.txt",),
    "libcrux-platform-0.0.4": (f"{UPSTREAM}/libcrux-2433086-LICENSE.txt",),
    "libcrux-secrets-0.0.8": (f"{UPSTREAM}/libcrux-2433086-LICENSE.txt",),
    "libcrux-sha3-0.0.12": (f"{UPSTREAM}/libcrux-2433086-LICENSE.txt",),
    "libcrux-traits-0.0.10": (f"{UPSTREAM}/libcrux-2433086-LICENSE.txt",),
    "rsqlite-vfs-0.2.0": (f"{UPSTREAM}/sqlite-wasm-rs-3d83184-LICENSE.txt",),
    "rtc-crypto-0.21.4": (f"{UPSTREAM}/rtc-1414099-LICENSE-MIT.txt",),
    "rtc-datachannel-0.21.4": (f"{UPSTREAM}/rtc-1414099-LICENSE-MIT.txt",),
    "rtc-dtls-0.21.4": (f"{UPSTREAM}/rtc-1414099-LICENSE-MIT.txt",),
    "rtc-sctp-0.21.4": (f"{UPSTREAM}/rtc-1414099-LICENSE-MIT.txt",),
    "rtc-shared-0.21.4": (f"{UPSTREAM}/rtc-1414099-LICENSE-MIT.txt",),
    "symphonia*-0.5.5": (f"{UPSTREAM}/Symphonia-6d533f2-LICENSE.txt",),
    "ndk-context-0.1.1": (f"{UPSTREAM}/android-ndk-rs-10f2ba3-LICENSE-MIT.txt",),
    "async-openai-0.42.3": (f"{UPSTREAM}/async-openai-23ec44c-LICENSE.txt",),
    "async-openai-macros-0.3.0": (f"{UPSTREAM}/async-openai-23ec44c-LICENSE.txt",),
    "dasp_sample-0.11.0": (f"{UPSTREAM}/dasp-97c3bb9-LICENSE-MIT.txt",),
    "ndk-0.9.0": (f"{UPSTREAM}/android-ndk-rs-10f2ba3-LICENSE-MIT.txt",),
    "ndk-sys-0.6.0+11769913": (f"{UPSTREAM}/android-ndk-rs-10f2ba3-LICENSE-MIT.txt",),
    "objc2-*-0.3.2": (f"{UPSTREAM}/objc2-7b1abfd-LICENSE.md",),
    "dispatch2-0.3.1": (f"{UPSTREAM}/objc2-7b1abfd-LICENSE.md",),
    "objc2-encode-4.1.0": (f"{UPSTREAM}/objc2-7b1abfd-LICENSE.md",),
    "block2-0.6.2": (f"{UPSTREAM}/objc2-7b1abfd-LICENSE.md",),
    "objc2-0.6.5": (f"{UPSTREAM}/objc2-7b1abfd-LICENSE.md",),
    "piper-plus-g2p-0.5.4": (f"{UPSTREAM}/piper-plus-8b0a1c0-LICENSE.md",),
    "profiling-1.0.18": (f"{UPSTREAM}/profiling-8271551-LICENSE-MIT.txt",),
    "profiling-procmacros-1.0.18": (f"{UPSTREAM}/profiling-8271551-LICENSE-MIT.txt",),
    "rhai_codegen-3.3.0": (f"{UPSTREAM}/rhai-aaf9090-LICENSE-MIT.txt",),
    "spirv-0.4.0+sdk-1.4.341.0": (f"{UPSTREAM}/rspirv-8afc3d0-LICENSE.txt",),
    "uuid-rng-internal-1.30.1": (f"{UPSTREAM}/uuid-a85493a-LICENSE-MIT.txt",),
    "valuable-0.1.1": (f"{UPSTREAM}/valuable-9efc29b-LICENSE.txt",),
    "vk-mem-0.5.0": (f"{UPSTREAM}/vk-mem-rs-967541e-LICENSE-MIT.txt",),
    "xgrammar-rs-0.2.8": (f"{UPSTREAM}/xgrammar-rs-f6dbafa-LICENSE.txt",),
    "zune-inflate-0.2.54": (f"{UPSTREAM}/zune-image-69502ce-LICENSE.md",),
    "jni-0.22.4": (f"{UPSTREAM}/jni-0.22.4-APACHE.txt", f"{UPSTREAM}/jni-0.22.4-MIT.txt"),
    "jni-macros-0.22.4": (f"{UPSTREAM}/jni-0.22.4-APACHE.txt", f"{UPSTREAM}/jni-0.22.4-MIT.txt"),
    "jni-sys-macros-0.4.1": (
        f"{UPSTREAM}/jni-sys-macros-0.4.1-APACHE.txt",
        f"{UPSTREAM}/jni-sys-macros-0.4.1-MIT.txt",
    ),
    "rustls-platform-verifier-android-0.2.0": (
        f"{UPSTREAM}/rustls-platform-verifier-android-0.2.0-APACHE.txt",
        f"{UPSTREAM}/rustls-platform-verifier-android-0.2.0-MIT.txt",
    ),
    "twilight-gateway-0.18.0": (f"{UPSTREAM}/twilight-0.18.0-ISC.txt",),
    "twilight-gateway-queue-0.18.0": (f"{UPSTREAM}/twilight-0.18.0-ISC.txt",),
    "twilight-model-0.18.0": (f"{UPSTREAM}/twilight-0.18.0-ISC.txt",),
    "bitcoin-consensus-encoding-1.3.0": (f"{UPSTREAM}/rust-bitcoin-CC0.txt",),
    "bitcoin-internals-0.7.0": (f"{UPSTREAM}/rust-bitcoin-CC0.txt",),
    "bitcoin-io-0.1.101": (f"{UPSTREAM}/rust-bitcoin-CC0.txt",),
    "bitcoin_hashes-0.14.101": (f"{UPSTREAM}/rust-bitcoin-CC0.txt",),
    "nostr-0.44.8": (f"{UPSTREAM}/nostr-0.44.8-MIT.txt",),
}


def cargo_metadata() -> dict[str, Any]:
    return json.loads(
        subprocess.check_output(
            [
                "cargo",
                "metadata",
                "--manifest-path",
                str(ROOT / MANIFEST),
                "--features",
                "parakeet",
                "--format-version",
                "1",
                "--locked",
            ],
            text=True,
        )
    )


def key(package: dict[str, Any]) -> str:
    return f"{package['name']}-{package['version']}"


def linked(metadata: dict[str, Any]) -> list[dict[str, Any]]:
    """The packages the extension links: those reachable from the root by
    normal dependencies, the root and the repository's own crates among
    them."""
    packages = {package["id"]: package for package in metadata["packages"]}
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    reached: set[str] = set()
    pending = [metadata["resolve"]["root"]]
    while pending:
        current = pending.pop()
        if current in reached:
            continue
        reached.add(current)
        pending.extend(
            dependency["pkg"]
            for dependency in nodes[current]["deps"]
            if any(kind["kind"] is None for kind in dependency["dep_kinds"])
        )
    return [packages[package_id] for package_id in sorted(reached)]


def ours(package: dict[str, Any]) -> bool:
    """Whether a package is the repository's own: a path crate, but not a copy
    of another project's under `vendor`."""
    vendored = Path(package["manifest_path"]).is_relative_to(ROOT / "vendor")
    return package["source"] is None and not vendored


def normal_dependencies(metadata: dict[str, Any]) -> list[str]:
    """Locked packages of others reachable from the root by normal dependencies."""
    return sorted(key(package) for package in linked(metadata) if not ours(package))


def taken_under(expression: str) -> set[str]:
    """The licenses a crate of this `expression` is taken under: of each
    choice it offers, MIT where it is one, else the first."""
    taken: set[str] = set()
    for term in expression.replace("/", " OR ").split(" AND "):
        choices = [choice.strip("() ") for choice in term.split(" OR ")]
        taken.add("MIT" if "MIT" in choices else choices[0])
    return taken


def wheel_license(metadata: dict[str, Any]) -> str:
    """The license expression that is true of the wheel: every license a
    linked crate is taken under, the project's own first."""
    taken: set[str] = set()
    for package in linked(metadata):
        taken |= taken_under(package["license"])
    own = [name for name in OWN_LICENSES if name in taken]
    return " AND ".join(own + sorted(taken - set(own)))


def configured(files: dict[str, tuple[str, ...]], package: dict[str, Any]) -> tuple[str, ...]:
    for pattern, paths in files.items():
        if fnmatch.fnmatchcase(key(package), pattern):
            return paths
    return ()


def notice_files(package: dict[str, Any]) -> list[tuple[str, Path]]:
    """Notice files of one package as (name shown in its heading, path).

    The package's own notices come first, then those of nested components.
    """
    source = Path(package["manifest_path"]).parent
    found = sorted(
        path
        for path in source.rglob("*")
        if path.is_file() and path.name.lower().startswith(NOTICE_PREFIXES)
    )
    own = [path for path in found if path.parent == source]
    if not own:
        own = [source / name for name in configured(CRATE_FILES, package)]
        own += [ROOT / name for name in configured(UPSTREAM_FILES, package)]
    if not own and package["source"].startswith(
        (
            "git+https://github.com/sboily/uzu?",
            "git+https://github.com/oxidezap/whatsapp-rust?",
            "git+https://github.com/anganyAI/aiortp?",
            "git+https://github.com/anganyAI/aiosipua?",
        )
    ):
        # These workspace crates use the license at their checkout root.
        checkout = next(parent for parent in source.parents if (parent / ".git").exists())
        own = [checkout / "LICENSE"]
    if not own:
        raise RuntimeError(f"Inspect missing notices for {package['name']} {package['version']}")
    nested = [path for path in found if path.parent != source]
    return [
        (path.relative_to(source).as_posix() if path.is_relative_to(source) else path.name, path)
        for path in own + nested
    ]


def render(metadata: dict[str, Any]) -> str:
    parts = [TITLE]
    packages = sorted(metadata["packages"], key=lambda item: (item["name"], item["version"]))
    for package in packages:
        if ours(package):
            # A crate of the repository: the notice of the code it ports.
            source = Path(package["manifest_path"]).parent
            for path in sorted(source.glob("LICENSE-*")):
                parts.append(
                    f"\n--- {key(package)}/{path.name} (code ported from it) ---\n\n"
                    + path.read_text(encoding="utf-8")
                )
            continue
        for name, path in notice_files(package):
            parts.append(
                f"\n--- {key(package)}/{name} ({package['license']}) ---\n\n"
                + path.read_text(encoding="utf-8")
            )
    text = "".join(parts)
    return "\n".join(line.rstrip() for line in text.splitlines()) + "\n"


def uncovered(notices: str) -> list[str]:
    """Locked packages of the shipped dependency graph that have no notice."""
    return [
        package
        for package in normal_dependencies(cargo_metadata())
        if f"\n--- {package}/" not in notices
    ]


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("action", choices=["write", "check"])
    parser.add_argument("notices", nargs="?", type=Path, help="Notices file to check")
    options = parser.parse_args()
    if options.action == "write":
        (ROOT / OUTPUT).write_text(render(cargo_metadata()), encoding="utf-8")
        return
    notices = options.notices or ROOT / OUTPUT
    missing = uncovered(notices.read_text(encoding="utf-8"))
    if missing:
        sys.exit(f"{notices}: no notice for {', '.join(missing)}")
    print(f"{notices}: notices cover every locked normal dependency")
    stated = tomllib.loads((ROOT / "pyproject.toml").read_text())["project"]["license"]
    true = wheel_license(cargo_metadata())
    if stated != true:
        sys.exit(f"pyproject.toml: the wheel's license is {true!r}, not {stated!r}")
    print(f"pyproject.toml: the license is that of what the wheel links: {true}")


if __name__ == "__main__":
    main()

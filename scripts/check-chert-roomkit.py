"""Exercise Chert against a RoomKit checkout with the RFC A.19 channel."""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import tempfile
from pathlib import Path


def main() -> None:
    root = Path(__file__).resolve().parents[1]
    core = Path(os.environ.get("ROOMKIT_RS_DIR", root.parent / "roomkit-rs")).resolve()
    if not (core / "crates/roomkit/src/providers/imessage.rs").is_file():
        raise SystemExit("Set ROOMKIT_RS_DIR to a roomkit-rs checkout with IMessageProvider")

    # The released core and the checkout can have different versions. Resolve
    # only Chert and its dependencies without changing either Cargo.lock.
    with tempfile.TemporaryDirectory(prefix="roomkit-chert-") as directory:
        workspace = Path(directory)
        for member in (
            "crates/roomkit-providers-chert",
            "crates/roomkit-providers-client",
            "crates/roomkit-providers-http",
            "bindings/python-forms",
        ):
            shutil.copytree(root / member, workspace / member, symlinks=True)
        for filename in ("Cargo.lock", "LICENSE", "clippy.toml", "rust-toolchain.toml"):
            shutil.copy(root / filename, workspace)
        manifest = (root / "Cargo.toml").read_text().split("[patch.crates-io]", 1)[0]
        manifest = manifest.replace(', "rust-examples"', "")

        def local_crate(match: re.Match[str]) -> str:
            name = match[1]
            path = json.dumps(str(core / "crates" / name))
            return f"{name} = {{ path = {path} }}"

        manifest = re.sub(
            r'^([\w-]+) = .*git = "https://github\.com/roomkit-live/roomkit-rs".*$',
            local_crate,
            manifest,
            flags=re.M,
        )
        (workspace / "Cargo.toml").write_text(manifest)
        env = dict(os.environ, ROOMKIT_IMESSAGE="1")
        env.setdefault("CARGO_TARGET_DIR", str(root / "target"))
        package = ["-p", "roomkit-providers-chert"]
        for command in (
            ["cargo", "test", *package],
            ["cargo", "clippy", *package, "--all-targets", "--", "-D", "warnings"],
        ):
            subprocess.run(command, cwd=workspace, env=env, check=True)


if __name__ == "__main__":
    main()

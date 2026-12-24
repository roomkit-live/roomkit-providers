"""Resolve the pinned runtime from installed distributions only."""

import sys
from importlib.metadata import PackageNotFoundError, distribution
from pathlib import Path


def library(vendor: str, version: str, provider: str) -> str:
    # Discover only the pinned C API from its installed distribution. Model
    # settings cannot supply an arbitrary shared library path.
    name = vendor.replace("_", "-")
    filename = {
        "win32": f"{name}-c-api.dll",
        "darwin": f"lib{name}-c-api.dylib",
    }.get(sys.platform, f"lib{name}-c-api.so")
    # CUDA wheels include their runtime. CPU wheels use the core distribution.
    try:
        package = distribution(name)
    except PackageNotFoundError:
        package = None
    if package is None or "+cuda" not in package.version:
        if provider == "cuda":
            raise ImportError(f"Install a {name} {version} CUDA wheel for provider='cuda'")
        try:
            package = distribution(f"{name}-core")
        except PackageNotFoundError:
            raise ImportError(f"Install roomkit-providers[{name}] to use {name}") from None
    if package.version.partition("+")[0] != version:
        raise ImportError(f"{name} requires the {version} runtime")
    path = Path(package.locate_file(f"{vendor}/lib/{filename}"))
    if not path.is_file():
        raise ImportError(f"The installed {name} runtime is missing {filename}")
    return str(path.resolve())

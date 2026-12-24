"""Load a module against fake dependencies without touching the shared one.

Reloading the shared module inside ``patch.dict(sys.modules, fakes)`` leaves
the fakes bound in its globals once the patch is gone, and every function of
the module reads those globals, whichever test imported it: a later test of
the same module then runs against the fakes.
"""

from __future__ import annotations

import importlib.util
import sys
from types import ModuleType
from unittest.mock import patch


def load_private_copy(name: str, fakes: dict[str, object]) -> ModuleType:
    """A fresh copy of module *name*, run with *fakes* in ``sys.modules``.

    The copy is registered under *name* only while it runs, as an import
    would: ``dataclasses`` reads a class's module there to resolve its string
    annotations. Leaving the patch puts the shared module back, so it, and
    every test using it, keep their real dependencies.
    """
    spec = importlib.util.find_spec(name)
    assert spec is not None and spec.loader is not None, name
    module = importlib.util.module_from_spec(spec)
    with patch.dict(sys.modules, fakes):
        sys.modules[name] = module
        spec.loader.exec_module(module)
    return module


def _varint(n: int) -> bytes:
    out = bytearray()
    while True:
        byte, n = n & 0x7F, n >> 7
        out.append(byte | (0x80 if n else 0))
        if not n:
            return bytes(out)


def _field(number: int, payload: bytes) -> bytes:
    return _varint(number << 3 | 2) + _varint(len(payload)) + payload


def onnx_bytes(**metadata: str) -> bytes:
    """A ModelProto: an ir_version, a graph to skip, then metadata_props."""
    model = _varint(1 << 3) + _varint(8)  # ir_version = 8 (a varint field)
    model += _field(7, b"\x0a" * 3000)  # graph: opaque bytes the reader skips
    for key, value in metadata.items():
        model += _field(14, _field(1, key.encode()) + _field(2, value.encode()))
    return model

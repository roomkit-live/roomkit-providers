"""Local duplex.cpp engine for the interruptible RoomKit provider."""

from __future__ import annotations

import json
import sys
from pathlib import Path

from .. import _native, _process
from ..llm._failure import failing_as_roomkit

__all__ = ["DuplexCppEngine"]


class DuplexCppEngine:
    """Own one model cache in the Rust provider's isolated DuplexKit worker."""

    def __init__(
        self,
        model: str | Path,
        library: str | Path,
        kit: str | Path,
        *,
        python: str | Path | None = None,
        context_size: int = 12288,
        max_tokens: int = 80,
        temperature: float = 0.0,
        template: str | None = None,
    ) -> None:
        _process.enter()
        cfg = json.dumps(
            dict(
                python=str(Path(python or sys.executable).absolute()),
                kit=str(Path(kit).absolute()),
                model=str(Path(model).absolute()),
                library=str(Path(library).absolute()),
                context_size=context_size,
                max_tokens=max_tokens,
                temperature=temperature,
                template=template,
            ),
            allow_nan=False,
        )
        _process.start()
        self._engine = _native.DuplexCpp(cfg)

    async def request(self, op: str, text: str = "", *, heard: str = "", rest: str = "") -> str:
        """Run one serialized command. Reset loads the model on first use."""
        _process.enter()
        with failing_as_roomkit():
            return await self._engine.request(
                json.dumps(dict(op=op, text=text, heard=heard, rest=rest))
            )

    async def close(self) -> None:
        """Release the worker, including its model and both KV sequences."""
        _process.enter()
        with failing_as_roomkit():
            await self._engine.close()

"""The code of a module, name by name: what holds the package's copies of
RoomKit's rules, which no ``__all__`` of RoomKit lists, to RoomKit's own
code (``test_buzz_source.py``, ``test_roomkit_imports.py``)."""

from __future__ import annotations

import ast
import inspect
from types import ModuleType


def definitions(module: ModuleType) -> dict[str, str]:
    """What `module` defines at its top, each name as the syntax tree of its
    code, docstrings left out: the code of two modules compares equal name by
    name, whatever their comments and docstrings say."""
    found: dict[str, str] = {}
    for node in ast.parse(inspect.getsource(module)).body:
        if isinstance(node, ast.FunctionDef | ast.AsyncFunctionDef):
            if ast.get_docstring(node) is not None:
                node.body = node.body[1:]
            found[node.name] = ast.dump(node)
        elif isinstance(node, ast.Assign | ast.AnnAssign):
            targets = node.targets if isinstance(node, ast.Assign) else [node.target]
            for target in targets:
                if isinstance(target, ast.Name):
                    found[target.id] = ast.dump(node)
    return found

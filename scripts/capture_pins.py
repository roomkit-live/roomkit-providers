"""The environment a capture runs in, pinned by a requirements file next to
the scripts: every distribution the capture's interpreter has, RoomKit
aside, each at one version, and the Python that runs it, written
``# python==X.Y.Z`` since a requirements file has no line for it.

The captures that run in one environment share its file,
``scripts/<family>_capture_requirements.txt``, which each names as its
``PINS_FILE``. A capture refuses to run in an interpreter that has other
distributions, other versions or another Python (``pins_header``, the first
call of its ``main``), and writes the pins in its fixtures' header: what a
fixture records then depends on the pins and the RoomKit it ran against, not
on the machine. The header names that RoomKit by its commit
(``roomkit_source``).
"""

from __future__ import annotations

import platform
import re
import subprocess
from importlib import metadata, util
from pathlib import Path
from typing import Any

REPOSITORY = Path(__file__).resolve().parent.parent

PYTHON = re.compile(r"#\s*python==(\S+)\s*$")
PIN = re.compile(r"([A-Za-z0-9][A-Za-z0-9._-]*)==(\S+)$")


def normalized(name: str) -> str:
    """A distribution's name as the package index compares it (PEP 503)."""
    return re.sub(r"[-_.]+", "-", name).lower()


def pins_of(requirements: Path) -> dict[str, str]:
    """The versions ``requirements`` pins, by distribution name, the
    Python's under ``python``. A line that is no comment and no exact pin
    is refused: a range would let two runs install different versions."""
    pins: dict[str, str] = {}
    for line in requirements.read_text(encoding="utf-8").splitlines():
        python = PYTHON.match(line)
        if python:
            pins["python"] = python[1]
            continue
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        pin = PIN.match(line)
        if pin is None:
            raise SystemExit(f"{requirements}: not an exact pin: {line}")
        pins[normalized(pin[1])] = pin[2]
    if "python" not in pins:
        raise SystemExit(f"{requirements}: no '# python==' line")
    return dict(sorted(pins.items()))


def installed(path: list[str] | None = None) -> dict[str, str]:
    """The distributions this interpreter has on ``path`` (``sys.path``
    unless given), RoomKit aside, by name, and its Python under ``python``.
    A name found twice is refused, naming where each lies: Python imports
    the first, which a directory put before the environment's own
    (``PYTHONPATH``) can hold at a version the pins do not."""
    found = metadata.distributions() if path is None else metadata.distributions(path=path)
    have: dict[str, str] = {}
    where: dict[str, list[str]] = {}
    for each in found:
        name = normalized(each.metadata["Name"])
        have.setdefault(name, each.version)
        where.setdefault(name, []).append(f"{each.version} in {each.locate_file('')}")
    twice = {name: places for name, places in where.items() if len(places) > 1}
    if twice:
        raise SystemExit(
            "a distribution is installed more than once:\n"
            + "\n".join(f"  {name}: {', '.join(places)}" for name, places in sorted(twice.items()))
        )
    have.pop("roomkit", None)
    have["python"] = platform.python_version()
    return have


def pinned(requirements: Path) -> dict[str, str]:
    """The pins of ``requirements``, once this interpreter is checked to
    have exactly them. Each difference is named otherwise, and the run
    stops before it writes anything."""
    pins, have = pins_of(requirements), installed()
    differences = [
        f"  {name}: pinned {pins.get(name, 'nothing')}, installed {have.get(name, 'nothing')}"
        for name in sorted(pins.keys() | have.keys())
        if pins.get(name) != have.get(name)
    ]
    if differences:
        raise SystemExit(
            f"this interpreter is not the environment {requirements.name} pins:\n"
            + "\n".join(differences)
        )
    return pins


def pins_header(pins_file: str) -> dict[str, Any]:
    """The members of a fixture's header that say its environment: the
    requirements file, named from the repository's root, and the pins it
    holds, once this interpreter is checked to be that environment
    (``pinned``)."""
    return {"pins_file": pins_file, "pins": pinned(REPOSITORY / pins_file)}


def git(directory: Path, *arguments: str) -> str | None:
    """What ``git`` answers in ``directory``, ``None`` when it fails."""
    command = ["git", "-C", str(directory), *arguments]
    found = subprocess.run(command, capture_output=True, text=True, check=False)
    return found.stdout if found.returncode == 0 else None


def roomkit_source() -> tuple[str | None, bool | None]:
    """The commit of the ``roomkit`` this interpreter imports, and whether
    its files had changes not committed: both ``None`` unless the package's
    own files are tracked by the repository that holds them. A package
    installed in a virtual environment inside some checkout is not that
    checkout's. Found without importing it, so that a script that does not
    import RoomKit, or an environment without httpx, can name it."""
    found = util.find_spec("roomkit")
    if found is None or found.origin is None:
        return None, None
    package = Path(found.origin).resolve().parent
    if git(package, "ls-files", "--error-unmatch", "__init__.py") is None:
        return None, None
    commit, changes = git(package, "rev-parse", "HEAD"), git(package, "status", "--porcelain", ".")
    if commit is None or changes is None:
        return None, None
    return commit.strip(), bool(changes.strip())

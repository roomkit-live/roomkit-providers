#!/usr/bin/env python3
"""Write the local models RoomKit's Python knows, for the local models crate.

The crate finds and downloads the same files, into the same directory, with
the same pinned SHA-256: a model downloaded from one language is used from the
other. The file is each model of ``roomkit.local_models.LOCAL_MODELS``.

Run it in the environment its ``PINS_FILE`` pins,
``scripts/http_capture_requirements.txt``
(``make python-local-models-catalogue``).
"""

from __future__ import annotations

import dataclasses
import json
from pathlib import Path

import roomkit
from capture_pins import pins_header, roomkit_source
from roomkit.local_models import LOCAL_MODELS

REPOSITORY = Path(__file__).resolve().parent.parent
# The environment the script runs in (``capture_pins``).
PINS_FILE = "scripts/http_capture_requirements.txt"
CATALOGUE = REPOSITORY / "crates/roomkit-providers-local-models/catalog/models.json"


def main() -> None:
    pinned = pins_header(PINS_FILE)
    commit, dirty = roomkit_source()
    catalogue = {
        "generator": "scripts/generate_local_models_catalogue.py",
        "roomkit_version": roomkit.__version__,
        "roomkit_commit": commit,
        "roomkit_dirty": dirty,
        **pinned,
        "models": [dataclasses.asdict(model) for model in LOCAL_MODELS],
    }
    CATALOGUE.parent.mkdir(parents=True, exist_ok=True)
    CATALOGUE.write_text(json.dumps(catalogue, indent=1) + "\n", encoding="utf-8")
    print(
        f"Wrote {CATALOGUE.relative_to(REPOSITORY)}: {len(LOCAL_MODELS)} models, "
        f"from roomkit {roomkit.__version__}"
    )


if __name__ == "__main__":
    main()

#!/usr/bin/env python3
"""Write the model catalogues of RoomKit's Python, for the OpenAI crate.

One file for OpenAI and one for each vendor the crate serves on the same
wire: DeepSeek, Kimi, MiniMax, xAI, Cerebras, Qwen and Meta. A provider reads from its vendor's file
what the vendor's own endpoint takes of each model: for OpenAI, whether Chat
Completions serves it, whether it takes function tools there and what
reasoning effort a turn with tools carries; for every vendor, the least
effort a model takes and whether it reads images. A file is each model of
the vendor's ``MODELS`` dumped with ``model_dump(mode="json")``, read by the
contract's ``ModelInfo``; ``images.json`` holds OpenAI's image models and
``openrouter_images.json`` OpenRouter's, ``xai_images.json`` xAI's and
``meta_images.json`` Meta's, read by the contract's ``ImageCatalogEntry``.

Run it in the environment its ``PINS_FILE`` pins,
``scripts/openai_capture_requirements.txt``
(``make python-openai-catalogue``).
"""

from __future__ import annotations

import json
from pathlib import Path

import roomkit
from capture_pins import pins_header, roomkit_source
from roomkit.providers.cerebras.models import MODELS as CEREBRAS
from roomkit.providers.deepseek.models import MODELS as DEEPSEEK
from roomkit.providers.kimi.models import MODELS as KIMI
from roomkit.providers.meta.image_models import MODELS as META_IMAGES
from roomkit.providers.meta.models import MODELS as META
from roomkit.providers.minimax.models import MODELS as MINIMAX
from roomkit.providers.openai.image_models import MODELS as OPENAI_IMAGES
from roomkit.providers.openai.models import MODELS as OPENAI
from roomkit.providers.openrouter.image_models import MODELS as OPENROUTER_IMAGES
from roomkit.providers.openrouter.models import MODELS as OPENROUTER
from roomkit.providers.qwen.models import MODELS as QWEN
from roomkit.providers.xai.image_models import MODELS as XAI_IMAGES
from roomkit.providers.xai.models import MODELS as XAI

REPOSITORY = Path(__file__).resolve().parent.parent
# The environment the script runs in (``capture_pins``).
PINS_FILE = "scripts/openai_capture_requirements.txt"
CATALOGUES = REPOSITORY / "crates/roomkit-providers-openai/catalog"

# The file of each vendor's catalogue. OpenAI's keeps the name it had when
# it was the crate's only one.
FILES = {
    "models.json": OPENAI,
    "deepseek.json": DEEPSEEK,
    "kimi.json": KIMI,
    "minimax.json": MINIMAX,
    "xai.json": XAI,
    "cerebras.json": CEREBRAS,
    "qwen.json": QWEN,
    "meta.json": META,
    "openrouter.json": OPENROUTER,
    # OpenAI's image models, disjoint from its conversational ones (RFC
    # §25.6): each an ImageModelInfo, its image capabilities with it.
    "images.json": OPENAI_IMAGES,
    # OpenRouter's image models, each with its image capabilities.
    "openrouter_images.json": OPENROUTER_IMAGES,
    # xAI's image models: which of them edit is their edit tag.
    "xai_images.json": XAI_IMAGES,
    # Meta's image models, each with its image capabilities.
    "meta_images.json": META_IMAGES,
}


def main() -> None:
    pinned = pins_header(PINS_FILE)
    CATALOGUES.mkdir(parents=True, exist_ok=True)
    for name, models in FILES.items():
        commit, dirty = roomkit_source()
        catalogue = {
            "generator": "scripts/generate_openai_catalogue.py",
            "roomkit_version": roomkit.__version__,
            "roomkit_commit": commit,
            "roomkit_dirty": dirty,
            **pinned,
            "models": [model.model_dump(mode="json") for model in models],
        }
        written = CATALOGUES / name
        written.write_text(json.dumps(catalogue, indent=1) + "\n", encoding="utf-8")
        print(
            f"Wrote {written.relative_to(REPOSITORY)}: {len(models)} models, "
            f"from roomkit {roomkit.__version__}"
        )


if __name__ == "__main__":
    main()

#!/usr/bin/env python3
"""Write what telegramify-markdown makes of each Markdown text of
``telegram_render_cases.py``, as RoomKit's Python Telegram provider calls
it, in ``python_telegram_render_cases.json``:

- ``convert``: ``telegramify_markdown.convert(text)``, the text and the
  entities of one message (the provider's rich messages);
- ``telegramify``: ``telegramify(text, render_mermaid=False,
  min_file_lines=40)``, the messages a text is sent in (its text
  messages), each a text and its entities, or a file's name and content.

Run it with a Python interpreter that has ``roomkit`` and its ``telegram``
extra installed. The fixture records the versions it was written with.
"""

from __future__ import annotations

import asyncio
import importlib.metadata
import json
import platform
from pathlib import Path
from typing import Any

from telegramify_markdown import convert, telegramify
from telegram_render_cases import all_cases

REPOSITORY = Path(__file__).resolve().parent.parent
FIXTURE = REPOSITORY / "crates/roomkit-providers-telegram/tests/fixtures/python_telegram_render_cases.json"
GENERATOR = "scripts/generate_telegram_render_cases.py"
CODE_BLOCK_FILE_LINES = 40

NOTES = {
    "markdown": "The text, as the provider is handed it.",
    "convert": (
        "telegramify_markdown.convert(markdown): the plain text and the entities, each as "
        "MessageEntity.to_dict gives it (offsets in UTF-16 code units)."
    ),
    "telegramify": (
        "telegramify(markdown, render_mermaid=False, min_file_lines=40): each message in "
        "order, a text and its entities, or a file's name and its content (UTF-8 text)."
    ),
}


def piece(box: Any) -> dict[str, Any]:
    kind = box.content_type.value
    if kind == "text":
        return {
            "type": "text",
            "text": box.text,
            "entities": [entity.to_dict() for entity in box.entities],
        }
    assert kind == "file", kind
    assert not box.caption_text and not box.caption_entities
    return {
        "type": "file",
        "file_name": box.file_name,
        "file_data": box.file_data.decode("utf-8"),
    }


async def case(name: str, markdown: str) -> dict[str, Any]:
    text, entities = convert(markdown)
    boxes = await telegramify(
        markdown, render_mermaid=False, min_file_lines=CODE_BLOCK_FILE_LINES
    )
    return {
        "name": name,
        "markdown": markdown,
        "convert": {"text": text, "entities": [entity.to_dict() for entity in entities]},
        "telegramify": [piece(box) for box in boxes],
    }


async def cases() -> list[dict[str, Any]]:
    return [await case(name, markdown) for name, markdown in all_cases()]


def main() -> None:
    fixture = {
        "generator": GENERATOR,
        "versions": {
            "python": platform.python_version(),
            "telegramify-markdown": importlib.metadata.version("telegramify-markdown"),
            "pyromark": importlib.metadata.version("pyromark"),
        },
        "notes": NOTES,
        "cases": asyncio.run(cases()),
    }
    FIXTURE.parent.mkdir(parents=True, exist_ok=True)
    FIXTURE.write_text(json.dumps(fixture, indent=1, ensure_ascii=True) + "\n")
    print(f"wrote {len(fixture['cases'])} cases to {FIXTURE.relative_to(REPOSITORY)}")


if __name__ == "__main__":
    main()

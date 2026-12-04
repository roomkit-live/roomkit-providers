#!/usr/bin/env python3
"""Write what telegramify-markdown makes of each Markdown text of
``telegram_render_cases.py``, as RoomKit's Python Telegram provider calls
it, in ``python_telegram_render_cases.json``:

- ``convert``: ``telegramify_markdown.convert(text)``, the text and the
  entities of one message (the provider's rich messages);
- ``telegramify``: ``telegramify(text, render_mermaid=False,
  min_file_lines=40)``, the messages a text is sent in (its text
  messages), each a text and its entities, or a file's name and content;
- ``rich``: ``telegramify_rich(text)``, the Rich Messages a text is sent in
  with ``rich_messages=True``, each as ``to_dict()`` gives it, or the
  error it raised (the provider then sends the text as entities).

Under ``rich_only``, the texts past a Rich Message's limits, of which only
``rich`` is captured. And, under ``splits``, what the rich path's binning makes of a text's
blocks under budgets far below Telegram's (``_bin_blocks`` over
``_walk_blocks_from_markdown``), so that every way a block is cut shows on
short texts.

Run it in the environment its ``PINS_FILE`` pins,
``scripts/messaging_capture_requirements.txt``. The fixture records the
versions it was written with.
"""

from __future__ import annotations

import asyncio
import importlib.metadata
import json
import platform
from pathlib import Path
from typing import Any

from capture_pins import pins_header
from telegramify_markdown import convert, telegramify, telegramify_rich
from telegramify_markdown.rich import _bin_blocks, _walk_blocks_from_markdown
from telegram_render_cases import all_cases, rich_only_cases, split_cases

REPOSITORY = Path(__file__).resolve().parent.parent
# The environment the script runs in (``capture_pins``).
PINS_FILE = "scripts/messaging_capture_requirements.txt"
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
    "rich": (
        "telegramify_rich(markdown): each Rich Message's to_dict() in order, or "
        "{\"error\": <class>, \"message\": <words>} where it raised."
    ),
    "splits": (
        "_bin_blocks(_walk_blocks_from_markdown(markdown), byte_limit, block_limit, "
        "is_rtl=None, skip_entity_detection=None, mode='html'): each message's HTML, or the "
        "error it raised."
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


def raised(error: Exception) -> dict[str, Any]:
    return {"error": type(error).__name__, "message": str(error)}


def rich(markdown: str) -> Any:
    try:
        return [message.to_dict() for message in telegramify_rich(markdown)]
    except Exception as error:
        return raised(error)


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
        "rich": rich(markdown),
    }


def split(name: str, markdown: str, byte_limit: int, block_limit: int) -> dict[str, Any]:
    messages: Any
    try:
        binned = _bin_blocks(
            _walk_blocks_from_markdown(markdown),
            byte_limit=byte_limit,
            block_limit=block_limit,
            is_rtl=None,
            skip_entity_detection=None,
            mode="html",
        )
        messages = [message.html for message in binned]
    except Exception as error:
        messages = raised(error)
    return {
        "name": name,
        "markdown": markdown,
        "byte_limit": byte_limit,
        "block_limit": block_limit,
        "messages": messages,
    }


async def cases() -> list[dict[str, Any]]:
    return [await case(name, markdown) for name, markdown in all_cases()]


def main() -> None:
    pinned = pins_header(PINS_FILE)
    fixture = {
        "generator": GENERATOR,
        "versions": {
            "python": platform.python_version(),
            "telegramify-markdown": importlib.metadata.version("telegramify-markdown"),
            "pyromark": importlib.metadata.version("pyromark"),
        },
        **pinned,
        "notes": NOTES,
        "cases": asyncio.run(cases()),
        "rich_only": [
            {"name": name, "markdown": markdown, "rich": rich(markdown)}
            for name, markdown in rich_only_cases()
        ],
        "splits": [split(*arguments) for arguments in split_cases()],
    }
    FIXTURE.parent.mkdir(parents=True, exist_ok=True)
    FIXTURE.write_text(json.dumps(fixture, indent=1, ensure_ascii=True) + "\n")
    written = (
        f"{len(fixture['cases'])} cases, {len(fixture['rich_only'])} rich only and "
        f"{len(fixture['splits'])} splits"
    )
    print(f"wrote {written} to {FIXTURE.relative_to(REPOSITORY)}")


if __name__ == "__main__":
    main()

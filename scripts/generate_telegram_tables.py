#!/usr/bin/env python3
"""Write as Rust the tables the Telegram crate ports from Python:

- telegramify-markdown's LaTeX to Unicode conversion
  (``crates/roomkit-providers-telegram/src/render/latex/tables.rs``);
- the media types Python's ``mimetypes`` guesses from a file's extension
  with no system file read (``crates/roomkit-providers-telegram/src/mime/tables.rs``),
  which httpx names a file part of a multipart body by;
- the characters Python's ``str.casefold`` folds otherwise than their
  lowercase (``crates/roomkit-providers-telegram/src/inbound/casefold.rs``),
  which ``mentions_bot`` compares a command's target and a mention with.

The tables are read from the module as Python built it, not from its source:
a key the source writes twice holds the value Python kept. Characters past
ASCII are written as ``\\u{...}`` escapes, so that none is lost or hidden in
the file. Run it in the environment its ``PINS_FILE`` pins,
``scripts/messaging_capture_requirements.txt``.
"""

from __future__ import annotations

import importlib.metadata
import mimetypes
import platform
from pathlib import Path

from capture_pins import pins_header
from telegramify_markdown.latex_escape.const import (
    COMBINING,
    FRAC_MAP,
    LATEX_STYLES,
    LATEX_SYMBOLS,
    NOT_MAP,
    SUBSCRIPTS,
    SUPERSCRIPTS,
    CombiningType,
)

REPOSITORY = Path(__file__).resolve().parent.parent
# The environment the script runs in (``capture_pins``).
PINS_FILE = "scripts/messaging_capture_requirements.txt"
TARGET = REPOSITORY / "crates/roomkit-providers-telegram/src/render/latex/tables.rs"
MIME = REPOSITORY / "crates/roomkit-providers-telegram/src/mime/tables.rs"
CASEFOLD = REPOSITORY / "crates/roomkit-providers-telegram/src/inbound/casefold.rs"
VERSION = importlib.metadata.version("telegramify-markdown")

KINDS = {
    CombiningType.FirstChar: "Combining::First",
    CombiningType.LastChar: "Combining::Last",
    CombiningType.EveryChar: "Combining::Every",
}


def rust(text: str) -> str:
    """``text`` as a Rust string literal, every character past ASCII and
    every control character escaped."""
    out = []
    for ch in text:
        if ch in '"\\':
            out.append("\\" + ch)
        elif 0x20 <= ord(ch) < 0x7F:
            out.append(ch)
        else:
            out.append(f"\\u{{{ord(ch):x}}}")
    return '"' + "".join(out) + '"'


def char(text: str) -> str:
    assert len(text) == 1, text
    literal = rust(text)[1:-1]
    return "'" + ("\\'" if literal == "'" else literal) + "'"


def pairs(table: dict[str, str]) -> str:
    rows = sorted(table.items())
    return "".join(f"    ({rust(k)}, {rust(v)}),\n" for k, v in rows)


def char_pairs(table: dict[str, str]) -> list[str]:
    return [f"({char(k)}, {rust(v)})" for k, v in sorted(table.items())]


def mime() -> None:
    lines = [
        "//! The media types Python's `mimetypes` guesses from a file's extension,",
        f"//! as Python {platform.python_version()} holds them with no system file read:",
        "//! its default `types_map`, `suffix_map` and `encodings_map`. Written by",
        "//! `scripts/generate_telegram_tables.py`: not edited by hand. Each table is",
        "//! sorted by its key, for a binary search.",
        "",
        "/// The media type of each extension: `_types_map_default`.",
        "pub(super) const TYPES: &[(&str, &str)] = &[",
        pairs(mimetypes._types_map_default).rstrip("\n"),
        "];",
        "",
        "/// The extensions that stand for two: `_suffix_map_default`.",
        "pub(super) const SUFFIXES: &[(&str, &str)] = &[",
        pairs(mimetypes._suffix_map_default).rstrip("\n"),
        "];",
        "",
        "/// The extensions of an encoding: `_encodings_map_default`.",
        "pub(super) const ENCODINGS: &[(&str, &str)] = &[",
        pairs(mimetypes._encodings_map_default).rstrip("\n"),
        "];",
        "",
    ]
    MIME.write_text("\n".join(lines))
    print(f"wrote {MIME.relative_to(REPOSITORY)} from Python {platform.python_version()}")


def casefold() -> None:
    folded = [
        (chr(c), chr(c).casefold())
        for c in range(0x110000)
        if chr(c).casefold() != chr(c).lower()
    ]
    lines = [
        "//! The characters Python's `str.casefold` folds otherwise than their",
        f"//! lowercase, as Python {platform.python_version()} folds them: each with its folding.",
        "//! Written by `scripts/generate_telegram_tables.py`: not edited by hand.",
        "//! Sorted by character, for a binary search.",
        "",
        "/// Each character and its folding.",
        "pub(super) const FOLDED: &[(char, &str)] = &[",
        *(f"    {row}," for row in char_pairs(dict(folded))),
        "];",
        "",
    ]
    CASEFOLD.write_text("\n".join(lines))
    print(f"wrote {CASEFOLD.relative_to(REPOSITORY)} from Python {platform.python_version()}")


def latex() -> None:
    lines = [
        "//! The tables of telegramify-markdown's LaTeX to Unicode conversion,",
        f"//! as telegramify-markdown {VERSION} builds them (MIT, Copyright (c) 2024",
        "//! Jasmine). Written by `scripts/generate_telegram_tables.py`: not",
        "//! edited by hand. Each table is sorted by its key, for a binary search.",
        "",
        "use super::Combining;",
        "",
        "/// The symbols a command stands for: `LATEX_SYMBOLS`.",
        "pub(super) const SYMBOLS: &[(&str, &str)] = &[",
        pairs(LATEX_SYMBOLS).rstrip("\n"),
        "];",
        "",
        "/// The mark a command puts on its argument, and where: `COMBINING`.",
        "pub(super) const COMBINING: &[(&str, char, Combining)] = &[",
    ]
    for command, (mark, kind) in sorted(COMBINING.items()):
        lines.append(f"    ({rust(command)}, {char(mark)}, {KINDS[kind]}),")
    lines += [
        "];",
        "",
        "/// The negations that have a character of their own: `NOT_MAP`.",
        "pub(super) const NOT_MAP: &[(&str, &str)] = &[",
        pairs(NOT_MAP).rstrip("\n"),
        "];",
        "",
        "/// The subscript of a character: `SUBSCRIPTS`.",
        "pub(super) const SUBSCRIPTS: &[(char, &str)] = &[",
        *(f"    {row}," for row in char_pairs(SUBSCRIPTS)),
        "];",
        "",
        "/// The superscript of a character: `SUPERSCRIPTS`.",
        "pub(super) const SUPERSCRIPTS: &[(char, &str)] = &[",
        *(f"    {row}," for row in char_pairs(SUPERSCRIPTS)),
        "];",
        "",
        "/// The characters a style command writes its argument's in:",
        "/// `LATEX_STYLES`.",
        "pub(super) const STYLES: &[(&str, &[(char, &str)])] = &[",
    ]
    for command, table in sorted(LATEX_STYLES.items()):
        rows = char_pairs(table)
        if not rows:
            lines.append(f"    ({rust(command)}, &[]),")
            continue
        # As rustfmt writes a tuple whose rows do not fit one line.
        lines += [
            "    (",
            f"        {rust(command)},",
            "        &[",
            *(f"            {row}," for row in rows),
            "        ],",
            "    ),",
        ]
    lines += [
        "];",
        "",
        "/// The fractions that have a character of their own: `FRAC_MAP`.",
        "pub(super) const FRACTIONS: &[((&str, &str), &str)] = &[",
    ]
    for (n, d), v in sorted(FRAC_MAP.items()):
        lines.append(f"    (({rust(n)}, {rust(d)}), {rust(v)}),")
    lines += ["];", ""]
    TARGET.write_text("\n".join(lines))
    print(f"wrote {TARGET.relative_to(REPOSITORY)} from telegramify-markdown {VERSION}")


def main() -> None:
    # The tables are Rust sources, with no header to write the pins in.
    pins_header(PINS_FILE)
    latex()
    mime()
    casefold()


if __name__ == "__main__":
    main()

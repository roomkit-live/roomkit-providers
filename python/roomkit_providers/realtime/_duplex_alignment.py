"""Map French word timestamps onto the original response."""

from __future__ import annotations

import math
import re
from decimal import Decimal
from typing import Any

from ._duplex_compat import DuplexPlayback

_WORD = re.compile(r"\w+")
# A hyphenated word must finish before it can be committed to memory.
_UNIT = re.compile(r"\w+(?:[-‑]\w+)*")
_SMALL = (
    "zéro un deux trois quatre cinq six sept huit neuf dix onze douze treize quatorze quinze seize"
).split()
_TENS = ("", "", "vingt", "trente", "quarante", "cinquante", "soixante")


def _french(n: int) -> list[str]:
    """Spoken components of a cardinal below 1000, ignoring silent plurals."""
    if n < len(_SMALL):
        return [_SMALL[n]]
    if n < 20:
        return ["dix", _SMALL[n - 10]]
    if n >= 100:
        hundreds, rest = divmod(n, 100)
        base = ([] if hundreds == 1 else [_SMALL[hundreds]]) + ["cent"]
    elif n >= 80:
        base, rest = ["quatre", "vingt"], n - 80
    else:
        tens = min(n // 10, 6)
        rest = n - tens * 10
        base = [_TENS[tens]]
        if rest in (1, 11):
            base.append("et")
    return base + (_french(rest) if rest else [])


def spoken(text: str) -> list[str]:
    parts = []
    for word in _WORD.findall(text.casefold()):
        if re.fullmatch(r"0|[1-9][0-9]{0,2}", word):
            parts.extend(_french(int(word)))
        elif word in {"vingts", "cents"}:
            parts.append(word[:-1])
        else:
            parts.append(word)
    return parts


def heard_prefix(text: str, words: list[dict[str, Any]], played_ms: int) -> str:
    """Allow many-to-one alignment, never committing an unfinished source word."""
    expected: list[str] = []
    ends: dict[int, int] = {}
    for unit in _UNIT.finditer(text):
        expected.extend(spoken(unit.group()))
        ends[len(expected)] = unit.end()
    count = 0
    playback = DuplexPlayback(text)
    previous = 0.0
    for item in words:
        try:
            end = float(item["end"])
            label = item["word"]
        except (KeyError, ValueError, TypeError):
            break
        if not isinstance(label, str) or not math.isfinite(end):
            break
        if end < previous or end > played_ms / 1000 or end <= 0:
            break
        parts = spoken(label)
        if expected[count : count + len(parts)] != parts:
            break
        count += len(parts)
        previous = end
        if parts and count in ends:
            playback.mark(text[: ends[count]], math.ceil(Decimal(str(end)) * 1000))
    return playback.heard(played_ms)


def recent_words(words: list[dict[str, Any]], sent_ms: int, input_ms: int) -> list[str]:
    """Limit echo matching to the mic window, allowing for device and room delay."""
    since = (sent_ms - input_ms - 350) / 1000
    recent = []
    for item in words:
        try:
            start = float(item.get("start", item["end"]))
            end = float(item["end"])
            label = item["word"]
        except (KeyError, ValueError, TypeError):
            continue
        if isinstance(label, str) and end >= since and 0 <= start < sent_ms / 1000:
            recent.extend(spoken(label))
    return recent

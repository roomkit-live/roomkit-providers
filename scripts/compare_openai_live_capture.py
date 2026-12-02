#!/usr/bin/env python3
"""Compare a loopback GPT-Live fixture to a sanitized vendor recording.

Usage: python scripts/compare_openai_live_capture.py hosted.json integrator.json

Each observed JSON message in the fixture must occur on the real wire, in the
same direction and order. The vendor also sends intermediate updates and more
audio. Identifiers may differ between sessions but must keep their identity.
WebSocket closing handshakes are tested locally; vendor recordings cover JSON.
"""

from __future__ import annotations

import argparse
import json
import re
from pathlib import Path
from typing import Any

FIXTURE = (
    Path(__file__).resolve().parents[1]
    / "crates/roomkit-providers-openai/tests/fixtures/python_live_cases.json"
)
CASES = {"hosted": "hosted_tool_result", "integrator": "integrator_delegation"}
METRICS = {"seconds", "expires_at", "input_tokens", "output_tokens"}


def audio_receipt(value: object) -> bool:
    return (
        isinstance(value, dict)
        and type(value.get("bytes")) is int
        and value["bytes"] > 0
        and isinstance(value.get("sha256"), str)
        and re.fullmatch(r"[0-9a-f]{64}", value["sha256"]) is not None
        and set(value) == {"bytes", "sha256"}
    )


def matches(
    expected: Any,
    actual: Any,
    ids: dict[str, str],
    exact_keys: bool,
    key: str = "",
    event_type: str = "",
) -> bool:
    if isinstance(expected, dict):
        if not isinstance(actual, dict) or (exact_keys and expected.keys() != actual.keys()):
            return False
        return all(
            k in actual
            and matches(v, actual[k], ids, exact_keys, k, expected.get("type", event_type))
            for k, v in expected.items()
        )
    if isinstance(expected, list):
        return (
            isinstance(actual, list)
            and len(expected) == len(actual)
            and all(matches(a, b, ids, exact_keys) for a, b in zip(expected, actual, strict=True))
        )
    if key == "id" or key.endswith("_id"):
        if not isinstance(actual, str) or not actual or actual == "<text>":
            return False
        if expected not in ids and actual in ids.values():
            return False
        return ids.setdefault(expected, actual) == actual
    if key == "audio" or (key == "delta" and event_type == "session.output_audio.delta"):
        return audio_receipt(actual)
    if key in METRICS:
        return type(actual) in (int, float) and actual >= 0
    if actual == "<text>":
        return isinstance(expected, str) and key in {
            "instructions",
            "description",
            "content",
            "arguments",
            "output",
        }
    return expected == actual


def compare(capture: dict[str, Any], fixture: dict[str, Any]) -> int:
    mode = capture["mode"]
    if capture["source"] != "vendor" or fixture["source"] != "loopback":
        raise ValueError("expected a vendor capture and a loopback fixture")
    if any(capture[k] != fixture[k] for k in ("roomkit_commit", "tokenizer")):
        raise ValueError("RoomKit revision or tokenizer differs")
    case = next(c for c in fixture["cases"] if c["name"] == CASES[mode])
    actual = capture["frames"]

    def client_controls(frames: list[dict[str, Any]]) -> list[str]:
        return [
            f["event"]["type"]
            for f in frames
            if f["direction"] == "client" and f["event"]["type"] != "session.input_audio.append"
        ]

    if client_controls(actual) != client_controls(case["frames"]):
        raise ValueError(f"{mode}: client control messages differ")
    for frame in actual:
        event = frame["event"]
        audio_key = {
            "session.input_audio.append": "audio",
            "session.output_audio.delta": "delta",
        }.get(event["type"])
        if audio_key and not audio_receipt(event.get(audio_key)):
            raise ValueError(f"{mode}: missing audio receipt")
    real = iter(actual)
    ids = {}
    matched = 0
    for frame in case["frames"]:
        if frame["direction"] not in {"client", "server"}:
            continue
        for candidate in real:
            trial = ids.copy()
            if candidate["direction"] == frame["direction"] and matches(
                frame["event"], candidate["event"], trial, frame["direction"] == "client"
            ):
                ids = trial
                matched += 1
                break
        else:
            raise ValueError(
                f"{mode}: no ordered match for {frame['direction']} "
                f"{frame['event']['type']} at frame {matched + 1}"
            )
    return matched


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("captures", nargs="+", type=Path)
    args = parser.parse_args()
    fixture = json.loads(FIXTURE.read_text())
    for path in args.captures:
        capture = json.loads(path.read_text())
        matched = compare(capture, fixture)
        print(
            f"{capture['mode']}: {matched} loopback messages matched "
            f"{len(capture['frames'])} recorded messages"
        )


if __name__ == "__main__":
    main()

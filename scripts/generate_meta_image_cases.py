#!/usr/bin/env python3
"""Write what RoomKit's Python Meta image provider sends and reads, case by case.

Each case runs ``MetaImageProvider`` once, a generation (the SDK's
``images.generate``) or an edit (JSON posted to ``/images/edits`` through the
same client), against a fake of the wire (``httpx2.MockTransport``: nothing
leaves this script), and records what ``generate_openai_image_cases.py``
records: the configuration, the request, each HTTP request and the answer the
fake gave it, and what Python gave, the images or the error.

Run it in the environment its ``PINS_FILE`` pins,
``scripts/openai_capture_requirements.txt``. The fixture records the versions
and the commit of ``roomkit`` it was written from.
"""

from __future__ import annotations

import asyncio
from pathlib import Path
from typing import Any

import httpx2
import openai
from capture_pins import pins_header
from generate_openai_image_cases import NOTES as IMAGE_NOTES
from generate_openai_image_cases import DrawnIds, comparison, sent
from openai import _base_client as sdk
from roomkit.providers.image import base as image_base
from roomkit.providers.meta.config import MetaImageConfig
from roomkit.providers.meta.image import MetaImageProvider
from wire_capture import Case, Wire, answered_texts, case_form, fixture_of, image_outcome, prepare, unique_names, write
from meta_image_cases import CASES

REPOSITORY = Path(__file__).resolve().parent.parent
# The environment the script runs in (``capture_pins``).
PINS_FILE = "scripts/openai_capture_requirements.txt"
FIXTURE = REPOSITORY / "crates/roomkit-providers-openai/tests/fixtures/python_meta_image_cases.json"

NOTES = {
    **IMAGE_NOTES,
    "config": "The keyword arguments of MetaImageConfig. The key is a placeholder.",
    "questioned": (
        "Where a case says questioned, it pins a behaviour of Python that is not settled, in "
        "the sentence given, which starts with its kind. 'A possible defect': one the "
        "maintainer is asked about. A replay may set the case aside, or expect otherwise once "
        "it is settled. The fixture lists their names under questioned."
    ),
}


async def run(case: Case) -> dict[str, Any]:
    """One case, as the fixture writes it."""
    image_base.uuid4 = DrawnIds()
    wire = Wire(case.name, case.replies, sent)
    transport = httpx2.MockTransport(wire)
    provider = MetaImageProvider(MetaImageConfig(**case.config), transport=transport)
    try:
        expected = await image_outcome(provider, case.call, case.request)
    finally:
        await provider.close()
    wire.all_asked_for()
    turn: dict[str, Any] = {"request": case.request, "exchanges": wire.exchanges, "expected": expected}
    compare = comparison(expected, answered_texts(case.replies))
    if compare is not None:
        turn["compare"] = compare
    return case_form(case, {}, [turn])


def main() -> None:
    pinned = pins_header(PINS_FILE)
    prepare(sdk, "OPENAI_")
    unique_names(CASES)
    cases = [asyncio.run(run(case)) for case in CASES]
    fixture = fixture_of(
        "scripts/generate_meta_image_cases.py", openai, NOTES, cases, pinned=pinned
    )
    write(FIXTURE, REPOSITORY, fixture, openai)


if __name__ == "__main__":
    main()

#!/usr/bin/env python3
"""Write what RoomKit's Python Microsoft Teams provider reads, case by
case, in fixtures.

- ``python_teams_inbound_cases.json``: what ``parse_teams_webhook``,
  ``parse_teams_activity``, ``is_bot_added`` and ``parse_teams_reactions``
  make of a Bot Framework activity's JSON (``teams_inbound_cases.py``).

Run it with a Python interpreter that has ``roomkit`` and its ``teams``
extra installed. Each fixture records the versions and the commit of
``roomkit`` it was written from.
"""

from __future__ import annotations

from pathlib import Path
from typing import Any

import botbuilder.core
import teams_inbound_cases
from roomkit.providers.teams import (
    is_bot_added,
    parse_teams_activity,
    parse_teams_reactions,
    parse_teams_webhook,
)
from sms_capture import given, inbound_run, write_fixture

REPOSITORY = Path(__file__).resolve().parent.parent
FIXTURES = REPOSITORY / "crates/roomkit-providers-teams/tests/fixtures"
GENERATOR = "scripts/generate_teams_cases.py"

INBOUND_NOTES = {
    "request": (
        "reader names the function called; payload is the activity as the application decoded "
        "it, a JSON value; channel_id is the channel parse_teams_webhook says the messages come "
        "from; bot_id, where given, is the bot id is_bot_added is passed."
    ),
    "expected": (
        "messages is the list of InboundMessage parse_teams_webhook gave, each dumped as JSON; "
        "fields the dict parse_teams_activity gave; added what is_bot_added decided; reactions "
        "the list parse_teams_reactions gave; error is what it raised. No port reproduces "
        "Python's classes: a replay compares that it failed, and its words where it chooses to."
    ),
}


def read(request: dict[str, Any]) -> dict[str, Any]:
    """What the named reader makes of an inbound request."""
    payload = request["payload"]
    reader = request["reader"]
    if reader == "parse_teams_webhook":
        return given(
            lambda: parse_teams_webhook(payload, request["channel_id"]),
            lambda read: {"messages": [message.model_dump(mode="json") for message in read]},
        )
    if reader == "parse_teams_activity":
        return given(lambda: parse_teams_activity(payload), lambda fields: {"fields": fields})
    if reader == "is_bot_added":
        bot_id = request.get("bot_id")
        return given(lambda: is_bot_added(payload, bot_id), lambda added: {"added": added})
    if reader == "parse_teams_reactions":
        return given(lambda: parse_teams_reactions(payload), lambda found: {"reactions": found})
    raise AssertionError(f"no reader {reader!r}")


def main() -> None:
    write_fixture(
        FIXTURES / "python_teams_inbound_cases.json",
        REPOSITORY,
        GENERATOR,
        INBOUND_NOTES,
        teams_inbound_cases.CASES,
        lambda case: inbound_run(case, read),
        sdk=botbuilder.core,
    )


if __name__ == "__main__":
    main()

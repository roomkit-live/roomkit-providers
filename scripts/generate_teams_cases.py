#!/usr/bin/env python3
"""Write what RoomKit's Python Microsoft Teams provider reads, case by
case, in fixtures.

- ``python_teams_config_cases.json``: what ``TeamsConfig`` keeps of its
  keyword arguments, as its JSON form writes it, and what its validator
  refuses (``teams_config_cases.py``).
- ``python_teams_signature_cases.json``: what ``verify_signature`` decides
  of a request's token and body, Microsoft's documents served by the case
  and the clock set to its instant (``teams_signature_cases.py``).
- ``python_teams_inbound_cases.json``: what ``parse_teams_webhook``,
  ``parse_teams_activity``, ``is_bot_added`` and ``parse_teams_reactions``
  make of a Bot Framework activity's JSON (``teams_inbound_cases.py``).

Run it with a Python interpreter that has ``roomkit`` and its ``teams``
extra installed. Each fixture records the versions and the commit of
``roomkit`` it was written from.
"""

from __future__ import annotations

import copy
from collections.abc import Iterator
from contextlib import contextmanager
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

import botbuilder.core
import jwt.api_jwt
import pydantic
import teams_config_cases
import teams_inbound_cases
import teams_signature_cases
from roomkit.providers.teams import (
    BotFrameworkTeamsProvider,
    TeamsConfig,
    _auth,
    is_bot_added,
    parse_teams_activity,
    parse_teams_reactions,
    parse_teams_webhook,
)
from sms_capture import given, inbound_run, payload_of, write_fixture
from wire_capture import Case, case_form, error_form

REPOSITORY = Path(__file__).resolve().parent.parent
FIXTURES = REPOSITORY / "crates/roomkit-providers-teams/tests/fixtures"
GENERATOR = "scripts/generate_teams_cases.py"

CONFIG_NOTES = {
    "config": "The keyword arguments of TeamsConfig. Every secret is a placeholder.",
    "expected": (
        "written is the configuration's model_dump(mode=\"json\"), its secrets masked as "
        "pydantic masks them; error is what it raised, with msg, the message of its first "
        "error as pydantic writes it."
    ),
}

SIGNATURE_NOTES = {
    "config": (
        "The keyword arguments of TeamsConfig. The app password is a placeholder: the check "
        "reads the app id alone."
    ),
    "request": (
        "What verify_signature(payload, signature) is passed: payload, the body as it arrived "
        "(its text where it is UTF-8, else its bytes in base64), and signature, the "
        "Authorization header's value. now is the instant, in seconds since the epoch, PyJWT "
        "reads the token's times against; documents are what each URL answers, in place of "
        "Microsoft's (an URL absent fails its fetch). The key cache is empty when a case starts."
    ),
    "expected": (
        "result is what verify_signature decided; fetched the URLs it asked, in order; error "
        "is what it raised."
    ),
}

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


class _Frozen(datetime):
    """The datetime PyJWT reads the time of, frozen at an instant."""

    instant = 0.0

    @classmethod
    def now(cls, tz: Any = None) -> datetime:  # type: ignore[override]
        return datetime.fromtimestamp(cls.instant, tz=tz or timezone.utc)


@contextmanager
def microsoft(documents: dict[str, Any], now: float) -> Iterator[list[str]]:
    """Microsoft's documents served from ``documents``, PyJWT's clock at
    ``now``, the key cache empty: the URLs fetched, in order."""
    fetched: list[str] = []

    def fetch(url: str) -> Any:
        fetched.append(url)
        return copy.deepcopy(documents[url])

    saved = (_auth._fetch_json, _auth._published, _auth._clock, jwt.api_jwt.datetime)
    _Frozen.instant = now
    _auth._fetch_json, _auth._published = fetch, {}
    _auth._clock, jwt.api_jwt.datetime = (lambda: 1000.0), _Frozen
    try:
        yield fetched
    finally:
        _auth._fetch_json, _auth._published, _auth._clock, jwt.api_jwt.datetime = saved


def configured(case: Case) -> dict[str, Any]:
    """What ``TeamsConfig(**config)`` keeps, as its JSON form writes it, or
    what it raised."""
    try:
        expected: dict[str, Any] = {
            "written": TeamsConfig(**case.config).model_dump(mode="json")
        }
    except pydantic.ValidationError as failed:
        expected = {"error": {**error_form(failed), "msg": failed.errors()[0]["msg"]}}
    return case_form(case, {}, [{"request": case.request, "expected": expected}])


def signature(case: Case) -> dict[str, Any]:
    """What ``verify_signature`` decides of the case's request, and the
    URLs it fetched, or the error it raised."""
    provider = BotFrameworkTeamsProvider(TeamsConfig(**case.config))
    signed = case.request
    with microsoft(signed["documents"], signed["now"]) as fetched:
        try:
            decided = provider.verify_signature(payload_of(signed["payload"]), signed["signature"])
            expected: dict[str, Any] = {"result": decided, "fetched": fetched}
        except Exception as failed:
            expected = {"error": error_form(failed)}
    return case_form(case, {}, [{"request": signed, "expected": expected}])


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
        FIXTURES / "python_teams_config_cases.json",
        REPOSITORY,
        GENERATOR,
        CONFIG_NOTES,
        teams_config_cases.CASES,
        configured,
        sdk=botbuilder.core,
    )
    write_fixture(
        FIXTURES / "python_teams_signature_cases.json",
        REPOSITORY,
        GENERATOR,
        SIGNATURE_NOTES,
        teams_signature_cases.CASES,
        signature,
        sdk=botbuilder.core,
    )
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

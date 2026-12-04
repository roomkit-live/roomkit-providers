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
- ``python_teams_cases.json``: each case builds
  ``BotFrameworkTeamsProvider`` and runs one of its calls that reach
  Microsoft (a send, a conversation created, the roster read) against a
  fake of Entra and of a channel's connector, put where urllib3 makes a
  request, under ``requests``, which MSAL and botbuilder's connector both
  send through: nothing leaves this script, and urllib3's tries again run
  as they would, their waits recorded and not taken. It records each
  request and the answer the fake gave it, what the call gave and the
  conversation references the provider kept (``teams_send_cases.py``).

Run it in the environment its ``PINS_FILE`` pins,
``scripts/teams_capture_requirements.txt``. Each fixture records the versions
and the commit of ``roomkit`` it was written from.
"""

from __future__ import annotations

import asyncio
import copy
import dataclasses
import io
from collections.abc import Iterator
from contextlib import contextmanager
from datetime import datetime, timezone
from http import HTTPStatus
from pathlib import Path
from typing import Any

import botbuilder.core
import botbuilder.core.conversation_reference_extension as continuation
import httpx
import jwt.api_jwt
import msal.oauth2cli.assertion as assertion
import pydantic
import teams_config_cases
import teams_inbound_cases
import teams_send_cases
import teams_signature_cases
import urllib3
from capture_pins import pins_header
from roomkit.models.event import ChannelData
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
from wire_capture import (
    Case,
    Clock,
    Measures,
    Wire,
    case_form,
    delivered_event,
    error_form,
    named_key,
    request_form,
)

REPOSITORY = Path(__file__).resolve().parent.parent
# The environment the script runs in (``capture_pins``).
PINS_FILE = "scripts/teams_capture_requirements.txt"
FIXTURES = REPOSITORY / "crates/roomkit-providers-teams/tests/fixtures"
GENERATOR = "scripts/generate_teams_cases.py"

CONFIG_NOTES = {
    "config": "The keyword arguments of TeamsConfig. Every secret is a placeholder.",
    "expected": (
        'written is the configuration\'s model_dump(mode="json"), its secrets masked as '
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


SEND_NOTES = {
    "config": (
        "The keyword arguments of TeamsConfig. The app password is a placeholder; the "
        "certificate's private key is a test-only key, generated for these cases and of no bot."
    ),
    "request": (
        "What the call is handed. A send: received, the activity the bot received, whose "
        "conversation reference save_conversation_reference keeps first; content, the content "
        "of the event the room delivers (an agent's message in room-1); thread_id, its channel "
        "data's thread; to, the conversation; twice, a second send of the same. A creation: "
        "its arguments. A roster read: received, and member_id or max_count."
    ),
    "exchanges": (
        "Each request as urllib3 made it: the authorization, content-type and accept headers "
        "alone; a form's client_secret named <config key>; timeouts, urllib3's connect and "
        "read. Its wait, where urllib3 tried again, is the wait it computed, from its backoff "
        "or the answer's Retry-After, not taken. MSAL's clock is stopped at 2026-01-01 and the "
        "ids it and botbuilder draw are minted: an assertion's jti "
        "00000000-0000-4000-8000-00000000000N, a continuation's activity id "
        "00000000-0000-1000-8000-00000000000N, N counting from 1 in each case."
    ),
    "expected": (
        "result is what the call returned: a send's ProviderResult, a conversation's id, a "
        "member (TeamsMember as dataclasses.asdict writes it) or the list of them; error is "
        "what it raised; measures, the measures a send wrote on the telemetry it was handed; "
        "stored, what the conversation store holds after the call (list_all())."
    ),
}


class _Minted:
    """``uuid.uuid1`` and ``uuid.uuid4`` as a module, each id counted
    instead of drawn: version 1 for botbuilder's continuation, 4 for MSAL's
    assertion."""

    def __init__(self) -> None:
        self.counted = {1: 0, 4: 0}

    def _next(self, version: int) -> str:
        self.counted[version] += 1
        return f"00000000-0000-{version}000-8000-{self.counted[version]:012d}"

    def uuid1(self) -> str:
        return self._next(1)

    def uuid4(self) -> str:
        return self._next(4)


def target_of(pool: Any, url: str) -> str:
    """The URL a request of urllib3's ``pool`` asks for ``url``, its target."""
    default = {"http": 80, "https": 443}[pool.scheme]
    port = "" if pool.port in (None, default) else f":{pool.port}"
    return f"{pool.scheme}://{pool.host}{port}{url}"


def teams_sent(request: httpx.Request) -> dict[str, Any]:
    """``request`` as the fixture writes it: its kept headers, a client
    secret named."""
    headers = {
        name: request.headers.get(name) for name in ("authorization", "content-type", "accept")
    }
    headers["authorization"] = named_key(headers["authorization"])
    written = request_form(request, headers)
    body = written["body"]
    if isinstance(body, dict) and "form" in body:
        body["form"] = [[name, named_key(value)] for name, value in body["form"]]
    return written


@contextmanager
def on_the_wire(wire: Wire) -> Iterator[_Minted]:
    """While it lasts, ``wire`` answers every request urllib3 makes, the
    waits between its tries recorded and not taken; MSAL's clock is stopped
    and the ids MSAL and botbuilder draw are minted."""
    make_request = urllib3.connectionpool.HTTPConnectionPool._make_request
    sleep = urllib3.util.retry.Retry.sleep
    saved = (assertion.time, assertion.uuid, continuation.uuid)

    def asked(
        pool: Any,
        conn: Any,
        method: str,
        url: str,
        body: Any = None,
        headers: Any = None,
        retries: Any = None,
        timeout: Any = None,
        chunked: bool = False,
        **kwargs: Any,
    ) -> Any:
        content = body.encode() if isinstance(body, str) else (body or b"")
        request = httpx.Request(
            method, target_of(pool, url), headers=dict(headers or {}), content=content
        )
        request.extensions["timeout"] = {
            "connect": timeout.connect_timeout,
            "read": timeout.read_timeout,
        }
        try:
            answered = wire.answer(request)
        except httpx.ConnectError:
            raise urllib3.exceptions.NewConnectionError(
                conn, "Failed to establish a new connection: [Errno 111] Connection refused"
            ) from None
        except httpx.ReadTimeout:
            raise urllib3.exceptions.ReadTimeoutError(
                pool, url, f"Read timed out. (read timeout={timeout.read_timeout})"
            ) from None
        return urllib3.HTTPResponse(
            body=io.BytesIO(answered.read()),
            headers=dict(answered.headers),
            status=answered.status_code,
            reason=HTTPStatus(answered.status_code).phrase,
            preload_content=kwargs.get("preload_content", True),
            decode_content=kwargs.get("decode_content", True),
            request_method=method,
            request_url=url,
            retries=retries,
        )

    def slept(retry: Any, response: Any = None) -> None:
        after = retry.get_retry_after(response) if response is not None else None
        if after is not None and retry.respect_retry_after_header:
            wire.exchanges[-1]["wait"] = {"seconds": after, "from": "the answer's headers"}
        else:
            wire.exchanges[-1]["wait"] = {
                "seconds": retry.get_backoff_time(),
                "from": "urllib3's backoff",
            }

    minted = _Minted()
    urllib3.connectionpool.HTTPConnectionPool._make_request = asked
    urllib3.util.retry.Retry.sleep = slept
    assertion.time = Clock()
    assertion.uuid = continuation.uuid = minted
    try:
        yield minted
    finally:
        urllib3.connectionpool.HTTPConnectionPool._make_request = make_request
        urllib3.util.retry.Retry.sleep = sleep
        assertion.time, assertion.uuid, continuation.uuid = saved


async def teams_outcome(
    provider: BotFrameworkTeamsProvider, call: str, request: dict[str, Any]
) -> dict[str, Any]:
    """What ``call`` of the provider gives for ``request``, or the error it
    raised; then what its conversation store holds."""
    measures = Measures()
    provider._telemetry = measures  # type: ignore[attr-defined]
    written: dict[str, Any]
    try:
        written = {"result": await teams_call(provider, call, request)}
    except Exception as failed:
        written = {"error": error_form(failed)}
    if call == teams_send_cases.SEND:
        written["measures"] = measures.written
    written["stored"] = await provider.conversation_store.list_all()
    return written


async def teams_call(
    provider: BotFrameworkTeamsProvider, call: str, request: dict[str, Any]
) -> Any:
    """The provider's ``call`` of ``request``, as JSON."""
    member = lambda found: None if found is None else dataclasses.asdict(found)  # noqa: E731
    if call == teams_send_cases.SEND:
        await provider.save_conversation_reference(request["received"])
        event = delivered_event(request["content"])
        if request["thread_id"] is not None:
            event = event.model_copy(
                update={"channel_data": ChannelData(thread_id=request["thread_id"])}
            )
        result = await provider.send(event, request["to"])
        if request.get("twice"):
            result = await provider.send(event, request["to"])
        return result.model_dump(mode="json")
    if call == teams_send_cases.SAVE_REFERENCE:
        await provider.save_conversation_reference(request["received"])
        return None
    if call == teams_send_cases.CREATE_PERSONAL:
        return await provider.create_personal_conversation(
            request["service_url"], request["user_id"], tenant_id=request["tenant_id"]
        )
    if call == teams_send_cases.CREATE_CHANNEL:
        return await provider.create_channel_conversation(
            request["service_url"], request["channel_id"], tenant_id=request["tenant_id"]
        )
    if call == teams_send_cases.GET_MEMBER:
        return member(await provider.get_member(request["received"], request["member_id"]))
    if call == teams_send_cases.LIST_MEMBERS:
        found = await provider.list_members(request["received"], max_count=request["max_count"])
        return [member(one) for one in found]
    raise AssertionError(f"no call {call!r}")


def sent_case(case: Case) -> dict[str, Any]:
    """One case of a call that reaches Microsoft, as the fixture writes it."""

    async def run() -> dict[str, Any]:
        wire = Wire(case.name, case.replies, teams_sent, http=httpx)
        with on_the_wire(wire):
            provider = BotFrameworkTeamsProvider(TeamsConfig(**case.config))
            try:
                expected = await teams_outcome(provider, case.call, case.request)
            finally:
                await provider.close()
        wire.all_asked_for()
        turn: dict[str, Any] = {"request": case.request, "exchanges": wire.exchanges}
        turn["expected"] = expected
        result = expected.get("result")
        if "error" in expected or (isinstance(result, dict) and result.get("error")):
            turn["compare"] = {"exactly": [], "message": "python"}
        return case_form(case, {}, [turn])

    return asyncio.run(run())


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
        expected: dict[str, Any] = {"written": TeamsConfig(**case.config).model_dump(mode="json")}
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
    pinned = pins_header(PINS_FILE)
    write_fixture(
        FIXTURES / "python_teams_config_cases.json",
        REPOSITORY,
        GENERATOR,
        CONFIG_NOTES,
        teams_config_cases.CASES,
        configured,
        sdk=botbuilder.core,
        pinned=pinned,
    )
    write_fixture(
        FIXTURES / "python_teams_signature_cases.json",
        REPOSITORY,
        GENERATOR,
        SIGNATURE_NOTES,
        teams_signature_cases.CASES,
        signature,
        sdk=botbuilder.core,
        pinned=pinned,
    )
    write_fixture(
        FIXTURES / "python_teams_inbound_cases.json",
        REPOSITORY,
        GENERATOR,
        INBOUND_NOTES,
        teams_inbound_cases.CASES,
        lambda case: inbound_run(case, read),
        sdk=botbuilder.core,
        pinned=pinned,
    )
    write_fixture(
        FIXTURES / "python_teams_cases.json",
        REPOSITORY,
        GENERATOR,
        SEND_NOTES,
        teams_send_cases.CASES,
        sent_case,
        sdk=botbuilder.core,
        pinned=pinned,
    )


if __name__ == "__main__":
    main()

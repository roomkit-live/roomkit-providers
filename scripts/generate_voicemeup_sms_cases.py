#!/usr/bin/env python3
"""Write what RoomKit's Python VoiceMeUp SMS provider sends, verifies and
reads, case by case, in three fixtures.

- ``python_voicemeup_sms_cases.json``: each case builds
  ``VoiceMeUpSMSProvider`` and runs its ``send`` once against a fake of
  VoiceMeUp's API (``httpx2.MockTransport`` in place of the transport of the
  client the provider makes: nothing leaves this script), and records the
  configuration, the request, each HTTP request and the answer the fake gave
  it, and what Python gave: its ``ProviderResult`` or the error it raised, and
  the measures it wrote on the telemetry a channel hands it
  (``voicemeup_sms_cases.py``).
- ``python_voicemeup_sms_signature_cases.json``: what ``verify_signature``
  does, which VoiceMeUp's provider does not implement
  (``voicemeup_sms_signature_cases.py``).
- ``python_voicemeup_sms_inbound_cases.json``: what ``parse_inbound``,
  ``extract_voicemeup_meta`` and ``extract_sms_meta`` make of a webhook's
  payload, what the meta read converts to, and how ``parse_inbound`` joins the
  two webhooks of a split MMS (``voicemeup_sms_inbound_cases.py``).

Run it in the environment its ``PINS_FILE`` pins,
``scripts/messaging_capture_requirements.txt``. Each fixture records the
versions and the commit of ``roomkit`` it was written from.
"""

from __future__ import annotations

import asyncio
from collections.abc import Callable
from itertools import takewhile
from pathlib import Path
from typing import Any

import httpx2
import voicemeup_sms_inbound_cases
import voicemeup_sms_signature_cases
from capture_pins import pins_header
from roomkit.models.delivery import InboundMessage
from roomkit.providers.sms.meta import extract_sms_meta, extract_voicemeup_meta
from roomkit.providers.voicemeup import VoiceMeUpConfig, VoiceMeUpSMSProvider
from sms_capture import (
    INBOUND_NOTES,
    SIGNATURE_NOTES,
    given,
    inbound_run,
    message_form,
    read_meta,
    send_notes,
    send_run,
    signature_run,
    write_fixture,
)
from voicemeup_sms_cases import CASES
from voicemeup_sms_inbound_cases import STEPS
from wire_capture import Case, case_form, prepare

REPOSITORY = Path(__file__).resolve().parent.parent
# The environment the script runs in (``capture_pins``).
PINS_FILE = "scripts/messaging_capture_requirements.txt"
FIXTURES = REPOSITORY / "crates/roomkit-providers-voicemeup/tests/fixtures"
GENERATOR = "scripts/generate_voicemeup_sms_cases.py"

SEND_NOTES = {
    **send_notes(
        "VoiceMeUpConfig",
        "VOICEMEUP_",
        "the body as the pairs of its form in the order sent, an empty value kept",
    ),
    "config": (
        "The keyword arguments of VoiceMeUpConfig. The auth token is a placeholder; it rides "
        "the body, as auth_token, written as it was sent."
    ),
}

VOICEMEUP_SIGNATURE_NOTES = {
    "config": "The keyword arguments of VoiceMeUpConfig. The auth token is a placeholder.",
    **SIGNATURE_NOTES,
}

INBOUND = {
    **INBOUND_NOTES,
    "inbound": (
        "A case whose call is inbound runs parse_inbound(payload, channel_id) on a provider "
        "of the case's configuration, with no event loop running (parse), and "
        "extract_voicemeup_meta(payload) (meta) on the same payload; one whose call is "
        "extract_sms_meta runs extract_sms_meta(provider, payload), provider as the request "
        "names it."
    ),
    "parse_inbound_steps": (
        "A case whose call is parse_inbound_steps builds one provider of its configuration, "
        "calls configure_mms(timeout_seconds, on_timeout) when configure_mms is not null "
        "(on_timeout: async, a coroutine function; sync, a function; null, none; each "
        "keeping the messages it is handed), then runs its steps in order, in one event "
        "loop. A parse step calls parse_inbound(parse, channel_id), in the loop or, where "
        "running_loop is false, before it runs; it gives a message or buffered. A wait step "
        "waits twice the timeout, so that every timer the steps before it started runs out "
        "first; it gives handed, the messages on_timeout was handed meanwhile. Nothing else "
        "runs between two steps. Once the steps are done the provider is closed and the "
        "timers still running are cancelled."
    ),
}


def construct(config: dict[str, Any]) -> VoiceMeUpSMSProvider:
    return VoiceMeUpSMSProvider(VoiceMeUpConfig(**config))


def send(case: Case) -> dict[str, Any]:
    return asyncio.run(send_run(case, construct))


def read(request: dict[str, Any], config: dict[str, Any]) -> dict[str, Any]:
    """What a provider's parser and the reader make of an inbound request;
    for an ``extract_sms_meta`` case, what the reader of the name given
    makes."""
    payload, channel = request["payload"], request["channel_id"]
    if "provider" in request:
        return {"meta": read_meta(lambda: extract_sms_meta(request["provider"], payload), channel)}
    provider = construct(config)
    try:
        parsed = given(lambda: provider.parse_inbound(payload, channel), message_form)
    finally:
        asyncio.run(provider.close())
    return {"parse": parsed, "meta": read_meta(lambda: extract_voicemeup_meta(payload), channel)}


def parsed(provider: VoiceMeUpSMSProvider, step: dict[str, Any]) -> dict[str, Any]:
    return given(lambda: provider.parse_inbound(step["parse"], step["channel_id"]), message_form)


async def taken(
    provider: VoiceMeUpSMSProvider,
    steps: list[dict[str, Any]],
    handed: list[InboundMessage],
    wait_seconds: float,
) -> list[dict[str, Any]]:
    """What each of ``steps`` gives, run in the event loop; the provider is
    closed once they are done."""
    given_steps: list[dict[str, Any]] = []
    try:
        for step in steps:
            if "parse" in step:
                given_steps.append(parsed(provider, step))
                continue
            before = len(handed)
            await asyncio.sleep(wait_seconds)
            given_steps.append(
                {"handed": [found.model_dump(mode="json") for found in handed[before:]]}
            )
    finally:
        await provider.close()
    return given_steps


def callbacks(handed: list[InboundMessage]) -> dict[str | None, Callable[..., Any] | None]:
    """The ``on_timeout`` callbacks a case names, each keeping what it is
    handed in ``handed``."""

    async def kept(message: InboundMessage) -> None:
        handed.append(message)

    def kept_now(message: InboundMessage) -> None:
        handed.append(message)

    return {"async": kept, "sync": kept_now, None: None}


def steps_run(case: Case) -> dict[str, Any]:
    """One ``parse_inbound_steps`` case, as the fixture writes it."""
    provider = construct(case.config)
    handed: list[InboundMessage] = []
    configure = case.request["configure_mms"]
    wait_seconds = 0.0
    if configure is not None:
        on_timeout = callbacks(handed)[configure["on_timeout"]]
        provider.configure_mms(timeout_seconds=configure["timeout_seconds"], on_timeout=on_timeout)
        wait_seconds = 2 * configure["timeout_seconds"]
    steps = case.request["steps"]
    before_loop = list(takewhile(lambda step: step.get("running_loop") is False, steps))
    given_steps = [parsed(provider, step) for step in before_loop]
    rest = steps[len(before_loop) :]
    if any(step.get("running_loop") is False for step in rest):
        raise AssertionError(f"{case.name}: a step outside the loop after one in it")
    if any("wait" in step for step in rest) and not wait_seconds:
        raise AssertionError(f"{case.name}: a wait with no timeout configured")
    given_steps += asyncio.run(taken(provider, rest, handed, wait_seconds))
    return case_form(case, {}, [{"request": case.request, "expected": {"steps": given_steps}}])


def inbound(case: Case) -> dict[str, Any]:
    if case.call == STEPS:
        return steps_run(case)
    return inbound_run(case, lambda request: read(request, case.config))


def main() -> None:
    pinned = pins_header(PINS_FILE)
    prepare(httpx2, "VOICEMEUP_")
    write_fixture(
        FIXTURES / "python_voicemeup_sms_cases.json",
        REPOSITORY,
        GENERATOR,
        SEND_NOTES,
        CASES,
        send,
        sdk=httpx2,
        http=httpx2,
        pinned=pinned,
    )
    write_fixture(
        FIXTURES / "python_voicemeup_sms_signature_cases.json",
        REPOSITORY,
        GENERATOR,
        VOICEMEUP_SIGNATURE_NOTES,
        voicemeup_sms_signature_cases.CASES,
        lambda case: signature_run(case, construct),
        sdk=httpx2,
        http=httpx2,
        pinned=pinned,
    )
    write_fixture(
        FIXTURES / "python_voicemeup_sms_inbound_cases.json",
        REPOSITORY,
        GENERATOR,
        INBOUND,
        voicemeup_sms_inbound_cases.CASES,
        inbound,
        sdk=httpx2,
        http=httpx2,
        pinned=pinned,
    )


if __name__ == "__main__":
    main()

#!/usr/bin/env python3
"""Write what RoomKit's Python Telegram provider sends, verifies and reads,
case by case, in four fixtures:

- ``python_telegram_cases.json``: each case builds ``TelegramBotProvider``
  and calls one of its methods once against a fake of the Bot API
  (``httpx2.MockTransport`` in place of the transport of the client the
  provider makes: nothing leaves this script), and records the
  configuration, the request, each HTTP request and the answer the fake
  gave it, and what Python gave, and the measures it wrote on the
  telemetry a channel hands it (``telegram_cases.py``);
- ``python_telegram_signature_cases.json``: what ``verify_signature``
  decides of a webhook's secret token;
- ``python_telegram_inbound_cases.json``: what ``parse_telegram_webhook``
  makes of an Update;
- ``python_telegram_reader_cases.json``: what the other readers give.

Python's ``mimetypes`` is kept to its own table (the host's ``mime.types``
files are not read), as the port reads it: a file part's type is then the
same on any machine. Run it in the environment its ``PINS_FILE`` pins,
``scripts/messaging_capture_requirements.txt``.
"""

from __future__ import annotations

import asyncio
import mimetypes
from pathlib import Path
from typing import Any

import httpx2
import telegram_cases
import telegram_inbound_cases
from capture_pins import pins_header
from roomkit.models.delivery import ProviderResult
from roomkit.providers.telegram import (
    TelegramBotProvider,
    TelegramConfig,
    entity_text,
    mentions_bot,
    parse_telegram_callback,
    parse_telegram_message,
    parse_telegram_update,
    parse_telegram_webhook,
)
from sms_capture import SIGNATURE_NOTES, given, inbound_run, payload_of, send_notes, sent, write_fixture
from wire_capture import (
    MULTIPART_PARTS,
    Case,
    Measures,
    Wire,
    case_form,
    error_form,
    prepare,
    send_outcome,
    send_case,
)

REPOSITORY = Path(__file__).resolve().parent.parent
# The environment the script runs in (``capture_pins``).
PINS_FILE = "scripts/messaging_capture_requirements.txt"
FIXTURES = REPOSITORY / "crates/roomkit-providers-telegram/tests/fixtures"
GENERATOR = "scripts/generate_telegram_cases.py"

NOTES = {
    **send_notes(
        "TelegramConfig", "TELEGRAM_", f"the JSON body as an object, or {MULTIPART_PARTS}"
    ),
    "request": (
        "The method called (method) and its arguments: for send, the content of the event the "
        "room delivers (an agent's message in room-1) and the chat."
    ),
    "result": (
        "What the method returned: a ProviderResult dumped as JSON; get_file's path or null "
        "(file_path); download_file's bytes as a list of integers or null (content); for "
        "set_webhook with then_verify, the result (set) and what verify_signature(b'{}', "
        "then_verify) then decided (verified), or the words of the error it raised."
    ),
}

SIGNATURE = {
    "config": "The keyword arguments of TelegramConfig. The secret is a placeholder.",
    **SIGNATURE_NOTES,
    "request": (
        "What verify_signature(payload, signature) is passed: payload, the body as it arrived, "
        "and signature, the X-Telegram-Bot-Api-Secret-Token header's value."
    ),
}

INBOUND = {
    "request": "payload is the Update as the application decoded it; channel_id the channel.",
    "parse": "messages is the list of InboundMessage parse_telegram_webhook gave, each dumped.",
}

READERS = {
    "request": "The function's arguments, by their names.",
    "result": (
        "What it returned, as JSON: a dataclass as its fields (a content dumped), None as null."
    ),
}


def construct(config: dict[str, Any]) -> TelegramBotProvider:
    return TelegramBotProvider(TelegramConfig(**config))


def dumped(result: ProviderResult) -> dict[str, Any]:
    return result.model_dump(mode="json")


async def called(provider: TelegramBotProvider, request: dict[str, Any]) -> Any:
    """What the method ``request`` names gave, as JSON."""
    arguments = {key: value for key, value in request.items() if key != "method"}
    method = request["method"]
    if method == "get_file":
        return {"file_path": await provider.get_file(**arguments)}
    if method == "download_file":
        content = await provider.download_file(**arguments)
        return {"content": None if content is None else list(content)}
    if method == "set_webhook":
        then_verify = arguments.pop("then_verify")
        result = dumped(await provider.set_webhook(**arguments))
        if then_verify is None:
            return result
        verified: Any
        try:
            verified = provider.verify_signature(b"{}", then_verify)
        except Exception as failed:
            verified = {"error": str(failed)}
        return {"set": result, "verified": verified}
    return dumped(await getattr(provider, method)(**arguments))


async def outcome(provider: TelegramBotProvider, request: dict[str, Any]) -> dict[str, Any]:
    if request["method"] == "send":

        async def send(event: Any) -> Any:
            # A delivery's retry sends the same event again.
            if request.get("twice"):
                await provider.send(event, request["to"])
            return await provider.send(event, request["to"])

        return await send_outcome(provider, send, request["content"])
    measures = Measures()
    provider._telemetry = measures
    written: dict[str, Any]
    try:
        written = {"result": await called(provider, request)}
    except Exception as failed:
        written = {"error": error_form(failed)}
    written["measures"] = measures.written
    return written


def run(case: Case) -> dict[str, Any]:
    async def go() -> dict[str, Any]:
        wire = Wire(case.name, case.replies, sent, http=httpx2)
        return await send_case(case, wire, lambda: construct(case.config), outcome)

    return asyncio.run(go())


def signature(case: Case) -> dict[str, Any]:
    provider = construct(case.config)
    signed = case.request
    try:
        decided = provider.verify_signature(payload_of(signed["payload"]), signed["signature"])
        expected: dict[str, Any] = {"result": decided}
    except Exception as failed:
        expected = {"error": error_form(failed)}
    finally:
        asyncio.run(provider.close())
    turn: dict[str, Any] = {"request": case.request, "expected": expected}
    if "error" in expected:
        turn["compare"] = {"exactly": [], "message": "python"}
    return case_form(case, {}, [turn])


def parsed(request: dict[str, Any]) -> dict[str, Any]:
    payload, channel = request["payload"], request["channel_id"]

    def messages(read: list[Any]) -> dict[str, Any]:
        return {"messages": [message.model_dump(mode="json") for message in read]}

    return {"parse": given(lambda: parse_telegram_webhook(payload, channel), messages)}


def form(value: Any) -> Any:
    """A reader's return value as JSON."""
    if value is None or isinstance(value, (bool, int, float, str)):
        return value
    if isinstance(value, dict):
        return {key: form(item) for key, item in value.items()}
    if isinstance(value, list):
        return [form(item) for item in value]
    if hasattr(value, "model_dump"):
        return value.model_dump(mode="json")
    return {name: form(getattr(value, name)) for name in value.__dataclass_fields__}


READ = {
    "parse_telegram_message": parse_telegram_message,
    "parse_telegram_update": parse_telegram_update,
    "parse_telegram_callback": parse_telegram_callback,
    "entity_text": entity_text,
    "mentions_bot": mentions_bot,
}


def reader(case: Case) -> dict[str, Any]:
    function = READ[case.call]
    expected = given(lambda: function(**case.request), lambda value: {"result": form(value)})
    return case_form(case, {}, [{"request": case.request, "expected": expected}])


def main() -> None:
    # The port reads Python's own table of media types: no host file.
    pinned = pins_header(PINS_FILE)
    mimetypes.knownfiles[:] = []
    mimetypes.init()
    prepare(httpx2, "TELEGRAM_")
    write_fixture(
        FIXTURES / "python_telegram_cases.json", REPOSITORY, GENERATOR, NOTES,
        telegram_cases.CASES, run,
        sdk=httpx2,
        http=httpx2,
        pinned=pinned,
    )
    write_fixture(
        FIXTURES / "python_telegram_signature_cases.json", REPOSITORY, GENERATOR, SIGNATURE,
        telegram_inbound_cases.SIGNATURES, signature,
        sdk=httpx2,
        http=httpx2,
        pinned=pinned,
    )
    write_fixture(
        FIXTURES / "python_telegram_inbound_cases.json", REPOSITORY, GENERATOR, INBOUND,
        telegram_inbound_cases.CASES, lambda case: inbound_run(case, parsed),
        sdk=httpx2,
        http=httpx2,
        pinned=pinned,
    )
    write_fixture(
        FIXTURES / "python_telegram_reader_cases.json", REPOSITORY, GENERATOR, READERS,
        telegram_inbound_cases.READERS, reader,
        sdk=httpx2,
        http=httpx2,
        pinned=pinned,
    )


if __name__ == "__main__":
    main()

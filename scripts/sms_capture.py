"""What the generators of the SMS providers' cases share, beyond a send's wire
(``wire_capture``): the content and the request of a send, how a request is
written, how a check of a webhook's signature is run and written, and how a
webhook's payload read by a parser and by the readers of ``WebhookMeta`` is
written.

Each vendor's generator writes three fixtures from three tables of cases: what
the provider sends and gives (``<vendor>_sms_cases.py``), what its
``verify_signature`` decides (``<vendor>_sms_signature_cases.py``), and what
its parser and the readers make of a webhook (``<vendor>_sms_inbound_cases.py``).
"""

from __future__ import annotations

import asyncio
import base64
import dataclasses
from collections.abc import Callable
from pathlib import Path
from typing import Any

import httpx2
from roomkit.models.delivery import InboundMessage
from roomkit.providers.sms import SMSProvider, WebhookMeta
from wire_capture import (
    Case,
    Wire,
    case_form,
    error_form,
    fixture_of,
    named_key,
    request_form,
    sms_case,
    unique_names,
    write,
)

# The numbers of a send: the configuration's sender, and the recipient.
FROM = "+15145551234"
TO = "+15145559999"

# The calls a signature case and an inbound case run.
VERIFY = "verify_signature"
INBOUND = "inbound"
READ_ANY = "extract_sms_meta"

# The channel a parsed message is said to come from.
CHANNEL = "sms-main"


# -- The content and the request of a send ---------------------------------------------


def text(body: str, **fields: Any) -> dict[str, Any]:
    return {"type": "text", "body": body, **fields}


def rich(body: str, **fields: Any) -> dict[str, Any]:
    return {"type": "rich", "body": body, **fields}


def media(url: str, mime_type: str = "image/jpeg", **fields: Any) -> dict[str, Any]:
    return {"type": "media", "url": url, "mime_type": mime_type, **fields}


def composite(*parts: dict[str, Any]) -> dict[str, Any]:
    return {"type": "composite", "parts": list(parts)}


def picture(at: int) -> str:
    """The URL of the ``at``-th picture of a message."""
    return f"https://cdn.example.com/p/{at}.jpg"


def pictures(count: int, caption: str | None = None) -> dict[str, Any]:
    """A composite of ``count`` pictures, after a text when ``caption``."""
    parts = [text(caption)] if caption is not None else []
    return composite(*parts, *(media(picture(at)) for at in range(count)))


# The contents no SMS provider has text or a picture to send of.
NOTHING_TO_SEND = {
    "an_empty_text": text(""),
    "an_empty_rich_message": rich(""),
    "a_template_without_a_body": {"type": "template", "template_id": "code"},
    "a_location": {"type": "location", "latitude": 45.5, "longitude": -73.6},
    "an_audio_message": {"type": "audio", "url": "https://cdn.example.com/a.ogg"},
    "a_video": {"type": "video", "url": "https://cdn.example.com/v.mp4"},
    "a_composite_of_a_location": composite(
        {"type": "location", "latitude": 45.5, "longitude": -73.6}
    ),
    "a_tool_call": {"type": "tool_call", "tool_name": "lookup", "tool_id": "call-1"},
    "an_edit": {
        "type": "edit",
        "target_event_id": "event-1",
        "new_content": text("Corrected."),
    },
}


def message(
    content: dict[str, Any] | None = None, to: str = TO, from_: str | None = None
) -> dict[str, Any]:
    """What a channel hands the provider's ``send``."""
    content = content if content is not None else text("Your order has shipped.")
    return {"content": content, "to": to, "from_": from_}


# -- How a send's request is written ---------------------------------------------------

# The headers the provider decides: its credentials, the body's type, and what
# httpx2 accepts by default.
KEPT_HEADERS = ("authorization", "content-type", "accept")


def written_authorization(value: str | None) -> str | None:
    """An ``authorization`` header as the fixture writes it: a bearer's key
    named, Basic credentials decoded as ``Basic <user>:<password>``, the
    password named."""
    if value is None or not value.startswith("Basic "):
        return named_key(value)
    decoded = base64.b64decode(value.removeprefix("Basic ")).decode("utf-8")
    return "Basic " + named_key(decoded)


def sent(request: httpx2.Request) -> dict[str, Any]:
    """``request`` as the fixture writes it."""
    headers = {name: request.headers.get(name) for name in KEPT_HEADERS}
    headers["authorization"] = written_authorization(headers["authorization"])
    return request_form(request, headers)


async def send_run(
    case: Case, construct: Callable[[dict[str, Any]], SMSProvider]
) -> dict[str, Any]:
    """One send case, as the fixture writes it: the provider ``construct``
    builds of the case's configuration, its client on httpx2."""
    wire = Wire(case.name, case.replies, sent, http=httpx2)
    return await sms_case(case, wire, lambda: construct(case.config))


# -- A webhook's signature -----------------------------------------------------------


def signed(
    payload: bytes | str, signature: str | None, timestamp: str | None = None, **more: Any
) -> dict[str, Any]:
    """The request of a signature check: the body as it arrived, as its text
    where it is UTF-8, else in base64; the signature and the timestamp
    headers as given; and the rest of what the check is passed (``url``,
    ``tolerance_seconds``)."""
    data = payload.encode("utf-8") if isinstance(payload, str) else payload
    try:
        body: dict[str, str] = {"text": data.decode("utf-8")}
    except UnicodeDecodeError:
        body = {"base64": base64.b64encode(data).decode("ascii")}
    return {"payload": body, "signature": signature, "timestamp": timestamp, **more}


def payload_of(written: dict[str, str]) -> bytes:
    if "text" in written:
        return written["text"].encode("utf-8")
    return base64.b64decode(written["base64"])


def verified(provider: SMSProvider, request: dict[str, Any]) -> dict[str, Any]:
    """What ``verify_signature`` decides of ``request``, or the error it
    raised."""
    more = {name: request[name] for name in ("url", "tolerance_seconds") if name in request}
    try:
        decided = provider.verify_signature(
            payload_of(request["payload"]), request["signature"], request["timestamp"], **more
        )
    except Exception as failed:
        return {"error": error_form(failed)}
    if not isinstance(decided, bool):
        raise AssertionError(f"verify_signature answered {decided!r}")
    return {"result": decided}


def signature_run(case: Case, construct: Callable[[dict[str, Any]], SMSProvider]) -> dict[str, Any]:
    """One signature case, as the fixture writes it: the provider
    ``construct`` builds of the case's configuration."""
    provider = construct(case.config)
    try:
        expected = verified(provider, case.request)
    finally:
        asyncio.run(provider.close())
    turn: dict[str, Any] = {"request": case.request, "expected": expected}
    if "error" in expected:
        turn["compare"] = {"exactly": [], "message": "python"}
    return case_form(case, {}, [turn])


# -- A webhook's payload ---------------------------------------------------------------


def given(call: Callable[[], Any], form: Callable[[Any], Any]) -> Any:
    """What ``call`` returns, as ``form`` writes it, or the error it raised."""
    try:
        value = call()
    except Exception as failed:
        return {"error": error_form(failed)}
    return form(value)


def message_form(message: InboundMessage | None) -> dict[str, Any]:
    """A parsed message as the fixture writes it: ``message``, dumped as
    JSON, or ``buffered`` where the parser kept the payload for later."""
    if message is None:
        return {"buffered": True}
    return {"message": message.model_dump(mode="json")}


def meta_form(meta: WebhookMeta) -> dict[str, Any]:
    """``meta``'s fields, its timestamp as ISO 8601."""
    fields = {item.name: getattr(meta, item.name) for item in dataclasses.fields(meta)}
    fields["timestamp"] = meta.timestamp.isoformat() if meta.timestamp is not None else None
    return fields


def read_meta(read: Callable[[], WebhookMeta], channel_id: str) -> dict[str, Any]:
    """What a reader of ``WebhookMeta`` gives, and what the meta it read
    says and converts to, each or the error it raised."""
    try:
        meta = read()
    except Exception as failed:
        return {"error": error_form(failed)}
    return {
        "fields": meta_form(meta),
        "is_inbound": given(lambda: meta.is_inbound, lambda value: value),
        "is_status": given(lambda: meta.is_status, lambda value: value),
        "to_inbound": given(lambda: meta.to_inbound(channel_id), message_form),
        "to_status": given(
            meta.to_status, lambda status: {"status": status.model_dump(mode="json")}
        ),
    }


def inbound(payload: dict[str, Any], channel_id: str = CHANNEL, **more: Any) -> dict[str, Any]:
    """The request of an inbound case: the payload as the application
    decoded it, and the channel its message is said to come from."""
    return {"payload": payload, "channel_id": channel_id, **more}


def inbound_run(case: Case, outcomes: Callable[[dict[str, Any]], dict[str, Any]]) -> dict[str, Any]:
    """One inbound case, as the fixture writes it: what ``outcomes`` gives of
    its request."""
    return case_form(case, {}, [{"request": case.request, "expected": outcomes(case.request)}])


# -- The notes and the fixtures ----------------------------------------------------------


def send_notes(config: str, variables: str, body: str) -> dict[str, str]:
    """The notes of a send fixture: ``config`` names the configuration's
    class, ``variables`` the prefix of the environment variables removed,
    ``body`` what the body of a request is written as."""
    return {
        "environment": f"Every {variables}* variable of the environment is removed before a "
        "case runs.",
        "config": f"The keyword arguments of {config}. Every secret is a placeholder.",
        "request": (
            "What the channel hands send(event, to, from_): the content of the event the room "
            "delivers (an agent's message in room-1), the recipient, and the sender, null "
            "where the channel passes none."
        ),
        "exchanges.request": (
            f"What Python sent, request by request: the method, the whole URL, {body}, and "
            "the headers the provider decides: authorization (a bearer's key replaced by "
            "<config key>, Basic credentials written decoded, as Basic <user>:<password>, the "
            "password replaced by <config key>), content-type and accept, each null where it "
            "was not sent. timeouts holds, in seconds, how long the request may wait to "
            "connect, for a read, for a write and for a connection of the pool."
        ),
        "expected": (
            "result is the ProviderResult send returned, dumped as JSON; error is what it "
            "raised, or what the configuration raised before any provider was built. "
            "measures are the measures send wrote on the telemetry it was handed: name, unit "
            "and attributes, the value (a duration) left out."
        ),
    }


SIGNATURE_NOTES = {
    "request": (
        "What verify_signature is passed: payload, the body as it arrived (its text where it "
        "is UTF-8, else its bytes in base64), signature and timestamp, the headers' values "
        "as given (null for none), and, where given, the other arguments of the call."
    ),
    "expected": (
        "result is what verify_signature answered; error is what it raised. No port "
        "reproduces Python's classes: a replay compares that it failed, and its words where "
        "it chooses to."
    ),
}

INBOUND_NOTES = {
    "request": (
        "payload is the webhook's body as the application decoded it, a JSON object; "
        "channel_id is the channel the message is said to come from."
    ),
    "message": (
        "message is the InboundMessage given, dumped as JSON; buffered says the parser kept "
        "the payload and gave nothing."
    ),
    "meta": (
        "meta is what the vendor's reader (extract_<vendor>_meta, or extract_sms_meta for a "
        "case whose call says so) gave: fields, the fields of the WebhookMeta it read, its "
        "timestamp in ISO 8601 or null; is_inbound and is_status, its two properties; "
        "to_inbound, the message to_inbound(channel_id) gave; to_status, the DeliveryStatus "
        "to_status() gave, dumped as JSON."
    ),
    "error": (
        "error is what a call raised. No port reproduces Python's classes: a replay compares "
        "that it failed, and its words where it chooses to."
    ),
}

QUESTIONED_NOTE = (
    "Where a case says questioned, it pins a behaviour of Python that is not settled, in the "
    "sentence given, which starts with its kind. 'A possible defect': to report upstream as "
    "one. 'A difference to decide': a point the maintainer decides before a port differs; no "
    "defect is claimed. A replay may set the case aside, or expect otherwise once it is "
    "settled. The fixture lists their names under questioned."
)


def write_fixture(
    path: Path,
    repository: Path,
    generator: str,
    notes: dict[str, str],
    cases: list[Case],
    run: Callable[[Case], dict[str, Any]],
    sdk: Any = httpx2,
    http: Any = httpx2,
    pinned: dict[str, Any] | None = None,
) -> None:
    """Run ``cases`` and write the fixture of what they gave at ``path``,
    the note on questioned cases added where one is. ``sdk`` is the package
    whose version the fixture names beside that of ``http``, the HTTP module
    the provider's client is of, ``pinned`` the environment it ran in
    (``capture_pins.pins_header``)."""
    unique_names(cases)
    written = [run(case) for case in cases]
    if any("questioned" in case for case in written) and "questioned" not in notes:
        notes = {**notes, "questioned": QUESTIONED_NOTE}
    fixture = fixture_of(generator, sdk, notes, written, http=http, pinned=pinned)
    write(path, repository, fixture, sdk, http=http)

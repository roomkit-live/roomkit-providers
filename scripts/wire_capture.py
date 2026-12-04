"""What the generators of a provider's wire cases share.

A generator runs RoomKit's Python provider case by case against a fake of the
wire and writes what was exchanged and what the provider returned. This
module holds what does not depend on the provider: what a case is, how the
fake answers, how an exchange, an outcome and a failure are written, and how
the fixture is put together.

``generate_openai_chat_cases.py`` and ``generate_anthropic_messages_cases.py``
each add what their provider and its SDK decide: where the fake sits, which
headers a request is written with, and whose words a failure's message holds.
"""

from __future__ import annotations

import base64
import email.parser
import email.policy
import importlib.metadata
import json
import logging
import os
import platform
import socket
import time
from collections.abc import AsyncIterator, Awaitable, Callable, Iterable
from dataclasses import dataclass, field, replace
from pathlib import Path
from types import ModuleType
from typing import Any
from urllib.parse import parse_qsl

import httpx2
import pydantic
import roomkit
from capture_pins import roomkit_source
from roomkit.models.delivery import ProviderResult
from roomkit.models.enums import ChannelType
from roomkit.models.event import EventContent, EventSource, RoomEvent
from roomkit.providers.ai import AIContext, AIImagePart, AIProvider, ProviderError
from roomkit.providers.email import EmailProvider
from roomkit.providers.image import (
    ImageAttempt,
    ImageGenerationError,
    ImageOptions,
    ImageProvider,
)
from roomkit.providers.messenger import MessengerProvider
from roomkit.providers.rcs import RCSProvider
from roomkit.providers.sms import SMSProvider

try:
    import httpx
except ImportError:  # The client capture's environment has httpx2 alone.
    httpx = None

KEY = "placeholder-not-a-key"
REQUEST_KEY = "placeholder-not-a-key-either"

JSON = {"content-type": "application/json"}
EVENTS = {"content-type": "text/event-stream"}

# How a fixture's notes say a multipart body is written (``multipart_form``).
MULTIPART_PARTS = (
    "its multipart parts, each as written: its name and a file's file name as its "
    "Content-Disposition writes them, their quotes kept, and its media type as its "
    "Content-Type writes it"
)

# The calls of a provider a case may run.
GENERATE = "generate"
TEXT = "generate_stream"
STREAM = "generate_structured_stream"
LISTING = "list_models"
# The calls of an image provider a case may run (RFC §25).
IMAGE_GENERATE = "image_generate"
IMAGE_WITH_OPTIONS = "image_generate_with_options"
# The call of an email provider a case runs (RFC §A.2).
EMAIL_SEND = "email_send"
# The call of an SMS provider a case runs (RFC §A.1).
SMS_SEND = "sms_send"
# The calls of an RCS provider a case may run (RFC §A.7).
RCS_SEND = "rcs_send"
RCS_CAPABILITY = "rcs_check_capability"
# The call of a Messenger provider a case runs (RFC §A.5).
MESSENGER_SEND = "messenger_send"
# The send of a webhook provider, send(event, to).
WEBHOOK_SEND = "webhook_send"

# How the reads of a body fail after its chunks.
LOST = "the connection is lost"
TIMEOUT = "the read times out"
# A connection the server resets once it read the request: it closes it
# with no linger, so the client reads a reset, not an end.
RESET = "the connection is reset"

# The fields of ``AIContext`` a provider reads: the contract's request.
REQUEST_FIELDS = {
    "messages",
    "system_prompt",
    "temperature",
    "max_tokens",
    "thinking_budget",
    "enable_thinking",
    "reasoning_effort",
    "tools",
    "response_schema",
    "metadata",
}

# The fields of ``AIResponse`` a host attaches, which no provider fills.
HOST_RESPONSE_FIELDS = {"tasks", "observations"}

# The instant every case runs at, in seconds since 1970: 2026-01-01T00:00:00Z.
NOW = 1767225600.0
CLOCK = "2026-01-01T00:00:00Z"

# The attributes of a ``ProviderError`` a replay reproduces exactly.
EXACT = ["class", "status_code", "retryable", "provider", "context_overflow", "before_request"]


# -- What a case is ---------------------------------------------------------------


@dataclass(frozen=True)
class Reply:
    """What the fake endpoint answers one request with."""

    status: int = 200
    headers: dict[str, str] = field(default_factory=dict)
    body: Any = None
    text: str | None = None
    chunks: list[str] | list[bytes] | None = None
    cut: str | None = None
    failure: str | None = None


@dataclass(frozen=True)
class Turn:
    """A call of a case's provider made before the case's own: its request,
    and what the fake answers it."""

    request: dict[str, Any]
    replies: tuple[Reply, ...]


@dataclass(frozen=True)
class Case:
    """One run of the provider."""

    name: str
    kinds: frozenset[str]
    call: str
    config: dict[str, Any]
    request: dict[str, Any]
    replies: tuple[Reply, ...]
    note: str | None = None
    sdk: str | None = None
    questioned: str | None = None
    before: tuple[Turn, ...] = ()


REFUSED = Reply(failure="connection refused")
TIMED_OUT = Reply(failure="timeout")

# What each client's transport sends with, kept as this module is imported,
# before a generator puts the wire in its place: a connection refused is
# made through it, to a port nothing listens on (`refused_where_nothing_listens`).
REAL_SENDS = {
    module: module.AsyncHTTPTransport.handle_async_request
    for module in (httpx2, httpx)
    if module is not None
}


def registrar(cases: list[Case]) -> Callable[..., None]:
    """The function a table of cases adds each of its cases with."""

    def case(
        name: str,
        kinds: str,
        call: str,
        config: dict[str, Any],
        request: dict[str, Any],
        *replies: Reply,
        note: str | None = None,
        sdk: str | None = None,
        before: tuple[Turn, ...] = (),
    ) -> None:
        kinds_named = frozenset(kinds.split())
        cases.append(
            Case(name, kinds_named, call, config, request, replies, note, sdk, before=before)
        )

    return case


def annotate(cases: list[Case], member: str, sentences: dict[str, str]) -> None:
    """Write ``sentences``, each under the name of its case, into ``member``
    of the cases."""
    by_name = {found.name: at for at, found in enumerate(cases)}
    for name, sentence in sentences.items():
        found = cases[by_name[name]]
        if getattr(found, member) is not None:
            raise AssertionError(f"{name} already says {member}")
        cases[by_name[name]] = replace(found, **{member: sentence})


# -- What the fake answers -----------------------------------------------------------


def answer(body: Any, status: int = 200, **headers: str) -> Reply:
    return Reply(status=status, headers={**JSON, **headers}, body=body)


def page(text: str, status: int, content_type: str = "text/html") -> Reply:
    return Reply(status=status, headers={"content-type": content_type}, text=text)


def stream(chunks: list[str] | list[bytes], *, cut: str | None = None, status: int = 200) -> Reply:
    """A streamed answer, read chunk by chunk; ``cut`` is how its reads fail
    after them, ``LOST`` or ``TIMEOUT``."""
    return Reply(status=status, headers=dict(EVENTS), chunks=chunks, cut=cut)


def half(body: Any, cut: str) -> Reply:
    """A whole answer whose body fails midway, ``LOST`` or ``TIMEOUT``."""
    text = json.dumps(body)
    return Reply(status=200, headers=dict(JSON), chunks=[text[: len(text) // 2]], cut=cut)


def cut_every(chunks: list[str], size: int) -> list[str]:
    """The same bytes, read ``size`` characters at a time."""
    whole = "".join(chunks)
    return [whole[at : at + size] for at in range(0, len(whole), size)]


def cut_inside_characters(chunks: list[str]) -> list[bytes]:
    """The same bytes, each character of several bytes read one byte at a
    time: a read ends before it, and after each of its bytes."""
    text = "".join(chunks)
    data = text.encode("utf-8")
    edges, at = {0, len(data)}, 0
    for character in text:
        size = len(character.encode("utf-8"))
        if size > 1:
            edges.update(range(at, at + size + 1))
        at += size
    ordered = sorted(edges)
    return [data[start:end] for start, end in zip(ordered, ordered[1:], strict=False)]


def one_byte_at_a_time(chunks: list[str]) -> list[bytes]:
    data = "".join(chunks).encode("utf-8")
    return [data[at : at + 1] for at in range(len(data))]


# -- The fake of the wire -------------------------------------------------------------


class Clock:
    """The ``time`` module, its clock stopped at ``NOW``."""

    def time(self) -> float:
        return NOW

    def __getattr__(self, name: str) -> Any:
        return getattr(time, name)


class MintedIds:
    """``uuid4`` for a call's minted id, counted instead of drawn."""

    def __init__(self) -> None:
        self.drawn: list[str] = []

    def __call__(self) -> Any:
        self.drawn.append(f"{len(self.drawn) + 1:012x}")
        return type("Drawn", (), {"hex": self.drawn[-1] + "0" * 20})()


def read_bytes(chunk: str | bytes) -> bytes:
    return chunk if isinstance(chunk, bytes) else chunk.encode("utf-8")


# The streams of a body read by read, one class per HTTP module: each
# module's response takes a stream of its own kind.
_CHUNKS: dict[str, type] = {}


def chunked(http: ModuleType, chunks: list[str] | list[bytes], cut: str | None) -> Any:
    """A body sent read by read through ``http``'s client; its reads then
    end, or fail as ``cut`` says, with ``http``'s own errors."""
    kind = _CHUNKS.get(http.__name__)
    if kind is None:

        class Chunks(http.AsyncByteStream):  # type: ignore[name-defined,misc]
            def __init__(self, chunks: list[str] | list[bytes], cut: str | None) -> None:
                self._chunks = chunks
                self._cut = cut

            async def __aiter__(self) -> AsyncIterator[bytes]:
                for chunk in self._chunks:
                    yield read_bytes(chunk)
                if self._cut == LOST:
                    # h11's words of a chunked body its connection ended,
                    # as a real connection shows (RMK-2469).
                    raise http.RemoteProtocolError(
                        "peer closed connection without sending complete message body "
                        "(incomplete chunked read)"
                    )
                if self._cut is not None:
                    raise http.ReadTimeout("The read operation timed out")

        kind = _CHUNKS[http.__name__] = Chunks
    return kind(chunks, cut)


def written_chunk(chunk: str | bytes) -> str | dict[str, str]:
    """The bytes of one read: as their text where they are UTF-8, else in
    hexadecimal."""
    data = read_bytes(chunk)
    try:
        return data.decode("utf-8")
    except UnicodeDecodeError:
        return {"hex": data.hex()}


def answered(reply: Reply) -> dict[str, Any]:
    """``reply`` as the fixture writes it."""
    if reply.failure is not None:
        return {"failure": reply.failure}
    written: dict[str, Any] = {"status": reply.status, "headers": reply.headers}
    if reply.chunks is not None:
        chunks = [written_chunk(chunk) for chunk in reply.chunks]
        return {**written, "chunks": chunks, "then": reply.cut or "the stream ends"}
    if reply.text is not None:
        return {**written, "text": reply.text}
    return {**written, "json": reply.body}


async def refused_where_nothing_listens(request: Any, http: ModuleType) -> None:
    """Sends ``request`` to a port of this machine nothing listens on,
    through ``http``'s own transport: the system refuses the connection, and
    the transport raises what the client raises of that, as the Buzz and
    Discord captures have theirs refused."""
    with socket.socket() as held:
        # Bound and held, never listened on: no other takes the port.
        held.bind(("127.0.0.1", 0))
        port = held.getsockname()[1]
        url = request.url.copy_with(scheme="http", host="127.0.0.1", port=port)
        moved = http.Request(request.method, url, headers=request.headers, content=request.content)
        moved.extensions = request.extensions
        async with http.AsyncHTTPTransport() as transport:
            await REAL_SENDS[http](transport, moved)
    raise AssertionError("a connection was made where nothing listens")


def response_of(reply: Reply, request: Any, http: ModuleType = httpx2) -> Any:
    """The response the fake gives for ``reply`` as ``http``'s client reads
    it, or the failure it raises: a connection refused in the words httpx
    raises of one, for a client that sends without awaiting (``Wire.answer``)."""
    if reply.failure == "connection refused":
        raise http.ConnectError("All connection attempts failed", request=request)
    if reply.failure == "timeout":
        raise http.ReadTimeout("The read operation timed out", request=request)
    if reply.failure == RESET:
        # What httpx raises where the server reset the connection once it
        # read the request, as a real connection shows: anyio's
        # BrokenResourceError has no words, nor has the ReadError httpx
        # makes of it (RMK-2469).
        raise http.ReadError("", request=request)
    if reply.chunks is not None:
        body = chunked(http, reply.chunks, reply.cut)
        return http.Response(reply.status, headers=reply.headers, stream=body)
    if reply.text is not None:
        return http.Response(reply.status, headers=reply.headers, text=reply.text)
    content = json.dumps(reply.body).encode("utf-8")
    return http.Response(reply.status, headers=reply.headers, content=content)


def named_key(value: str | None, request_key: str | None = REQUEST_KEY) -> str | None:
    """A header's value with its key replaced by which key it was: the
    configuration's, or the one the request carries."""
    if value is None:
        return None
    named = value
    if request_key is not None:
        named = named.replace(request_key, "<request key>")
    named = named.replace(KEY, "<config key>")
    # Every placeholder starts as the configuration's does: one that is
    # neither of the two would be written as the configuration's and more.
    if KEY in named or "<config key>-" in named:
        raise AssertionError("a header holds a key the fixture cannot name")
    return named


def request_form(request: Any, headers: dict[str, Any]) -> dict[str, Any]:
    """``request`` as the fixture writes it, with the ``headers`` its
    generator keeps of it. A multipart body is written as its parts, in
    order (``multipart_form``), its content type without its boundary; a
    form, as its pairs of name and value, in order, an empty value kept."""
    content_type = request.headers.get("content-type") or ""
    if content_type.startswith("multipart/form-data"):
        if "content-type" in headers:
            headers = {**headers, "content-type": "multipart/form-data"}
        body: Any = {"multipart": multipart_form(request.content, content_type)}
    elif content_type.startswith("application/x-www-form-urlencoded"):
        pairs = parse_qsl(request.content.decode(), keep_blank_values=True, strict_parsing=True)
        body = {"form": [list(pair) for pair in pairs]}
    else:
        body = json.loads(request.content) if request.content else None
    return {
        "method": request.method,
        "url": str(request.url),
        "headers": headers,
        "timeouts": request.extensions["timeout"],
        "body": body,
    }


def multipart_form(content: bytes, content_type: str) -> list[dict[str, Any]]:
    """The parts of a ``multipart/form-data`` body, in order, as the client
    wrote them: each its ``name`` and, for a file, its ``filename``, the
    parameters of its Content-Disposition as written (``written_parameter``),
    and its ``content_type``, its Content-Type header as written (a file's
    null where it has none, a field's only where it has one); then its
    value, a field's under ``text``, a file's bytes under ``base64``. A file
    is a part whose Content-Disposition names a ``filename``.

    Nothing is unquoted, unescaped, stripped, folded in case or defaulted:
    a replay compares the parts its provider wrote to these as written, so
    that a name padded, quoted or escaped otherwise than Python's client
    writes it is a difference. ``email`` only splits the body into parts."""
    message = email.parser.BytesParser(policy=email.policy.HTTP).parsebytes(
        b"Content-Type: " + content_type.encode() + b"\r\n\r\n" + content
    )
    parts = []
    for item in message.iter_parts():
        headers = written_headers(item.raw_items())
        disposition = headers.get("content-disposition", "")
        written: dict[str, Any] = {"name": written_parameter(disposition, "name")}
        filename = written_parameter(disposition, "filename")
        data = item.get_payload(decode=True) or b""
        if filename is not None:
            written["filename"] = filename
            written["content_type"] = headers.get("content-type")
            written["base64"] = base64.b64encode(data).decode()
        else:
            if "content-type" in headers:
                written["content_type"] = headers["content-type"]
            written["text"] = data.decode("utf-8")
        parts.append(written)
    return parts


def written_headers(raw: Iterable[tuple[str, str]]) -> dict[str, str]:
    """The headers of a part as written, by their names in lower case, the
    first of a name kept: each value as it came, its bytes read as UTF-8,
    without the white space (space, tab) at its ends, which HTTP does not
    count in a value. ``raw`` is ``email``'s ``raw_items()``: its parser
    reads a header's bytes as ASCII, any other byte escaped."""
    headers: dict[str, str] = {}
    for name, value in raw:
        text = value.encode("ascii", "surrogateescape").decode("utf-8")
        headers.setdefault(name.strip(" \t").lower(), text.strip(" \t"))
    return headers


def written_parameter(value: str, wanted: str) -> str | None:
    """The parameter ``wanted`` of a header's ``value``, as written: past the
    value's first item, the first parameter named ``wanted``, in that case,
    its value from past its ``=`` to the ``;`` that ends it, quotes and
    backslashes kept, without the white space (space, tab) at its ends;
    ``""`` for a parameter written without a ``=``; None where none is
    named so. The value is split at each ``;`` outside a quoted string, in
    which a backslash escapes the character after it."""
    for parameter in split_parameters(value)[1:]:
        name, _, written = parameter.partition("=")
        if name.strip(" \t") == wanted:
            return written.strip(" \t")
    return None


def split_parameters(value: str) -> list[str]:
    """``value`` split at each ``;`` outside a quoted string, in which a
    backslash escapes the character after it: its first item, then each
    parameter as written."""
    pieces: list[str] = []
    start, quoted, escaped = 0, False, False
    for at, char in enumerate(value):
        if escaped:
            escaped = False
        elif quoted and char == "\\":
            escaped = True
        elif char == '"':
            quoted = not quoted
        elif char == ";" and not quoted:
            pieces.append(value[start:at])
            start = at + 1
    pieces.append(value[start:])
    return pieces


@dataclass
class Wire:
    """The fake endpoint of one call: its replies in order, and what was
    exchanged. ``sent`` writes a request as the fixture holds it."""

    name: str
    replies: tuple[Reply, ...]
    sent: Callable[[Any], dict[str, Any]]
    exchanges: list[dict[str, Any]] = field(default_factory=list)
    # The HTTP module of the SDK's client, whose responses the fake gives.
    http: ModuleType = httpx2

    async def __call__(self, request: Any) -> Any:
        reply = self.recorded(request)
        if reply.failure == REFUSED.failure:
            await refused_where_nothing_listens(request, self.http)
        return response_of(reply, request, self.http)

    def answer(self, request: Any) -> Any:
        """What ``__call__`` answers, for a client that sends without
        awaiting: google-auth's and MSAL's, on ``requests``. A connection
        refused is raised in httpx2's words of one (``response_of``): a real
        one would be said in urllib3's, which name its port."""
        return response_of(self.recorded(request), request, self.http)

    def recorded(self, request: Any) -> Reply:
        """The reply to ``request``, the case's next, its exchange
        recorded: the request as the client held it, one refused as it
        asked for the connection."""
        asked = len(self.exchanges)
        if asked >= len(self.replies):
            raise AssertionError(f"{self.name}: a request more than the case answers")
        reply = self.replies[asked]
        self.exchanges.append({"request": self.sent(request), "response": answered(reply)})
        return reply

    def record_waits(self, clients: Any, sdk: ModuleType) -> None:
        """Record the wait the SDK computes before each next try, and take
        none: its longest, and whether the answer's headers decided it.
        ``clients`` is one client of the SDK, or the class of all of them;
        ``sdk`` is the module of the SDK that draws the wait."""
        compute = clients._calculate_retry_timeout

        def recorded(*args: Any, **kwargs: Any) -> float:
            sdk.random = lambda: 0.0
            longest = compute(*args, **kwargs)
            sdk.random = lambda: 1.0
            decided = longest == compute(*args, **kwargs)
            source = "the answer's headers" if decided else "the SDK's backoff"
            self.exchanges[-1]["wait"] = {"seconds": longest, "from": source}
            return 0.0

        clients._calculate_retry_timeout = recorded

    def all_asked_for(self) -> None:
        if len(self.exchanges) != len(self.replies):
            raise AssertionError(f"{self.name}: {len(self.replies)} replies, not all asked for")


# -- What a call gives ----------------------------------------------------------------


def error_form(failed: BaseException) -> dict[str, Any]:
    """An error as the fixture writes it."""
    form: dict[str, Any] = {
        "class": type(failed).__name__,
        "message": str(failed.args[0]) if failed.args else "",
        "text": str(failed),
    }
    if isinstance(failed, ProviderError):
        form.update({name: value for name, value in sorted(vars(failed).items())})
    cause = failed.__cause__
    form["raised_from"] = type(cause).__name__ if cause is not None else None
    json.dumps(form)
    return form


async def outcome(provider: AIProvider, call: str, context: AIContext) -> dict[str, Any]:
    """What ``call`` returns for ``context``, or what it gave before it
    failed and the error it raised."""
    given: list[Any] = []
    try:
        if call == GENERATE:
            response = await provider.generate(context)
            return {"response": response.model_dump(mode="json", exclude=HOST_RESPONSE_FIELDS)}
        if call == LISTING:
            models = await provider.list_models()
            return {"models": [model.model_dump(mode="json") for model in models]}
        if call == TEXT:
            async for text in provider.generate_stream(context):
                given.append(text)
            return {"text": given}
        async for event in provider.generate_structured_stream(context):
            given.append(event.model_dump(mode="json"))
        return {"events": given}
    except Exception as failed:
        if call in (GENERATE, LISTING):
            return {"error": error_form(failed)}
        key = "text" if call == TEXT else "events"
        return {key: given, "error": error_form(failed)}


def image_error_form(failed: BaseException) -> dict[str, Any]:
    """An image generation's error as the fixture writes it: as
    ``error_form``, an ``ImageGenerationError``'s attempts and images
    dumped."""
    if not isinstance(failed, ImageGenerationError):
        return error_form(failed)
    attempts, results = failed.attempts, failed.results
    del failed.attempts, failed.results
    try:
        form = error_form(failed)
    finally:
        failed.attempts, failed.results = attempts, results
    form["attempts"] = [attempt.model_dump(mode="json") for attempt in attempts]
    form["results"] = [result.model_dump(mode="json") for result in results]
    return form


async def image_outcome(
    provider: ImageProvider, call: str, request: dict[str, Any]
) -> dict[str, Any]:
    """What ``call`` of an image provider returns for ``request``, or the
    error it raised, and, for a request with a ``progress`` callback, every
    attempt the callback was told of, in order (``record``), the callback
    failing when told of a succeeded one (``fail``)."""
    told: list[dict[str, Any]] = []

    async def record(attempt: ImageAttempt) -> None:
        told.append(attempt.model_dump(mode="json"))

    async def fail(attempt: ImageAttempt) -> None:
        await record(attempt)
        if attempt.status == "succeeded":
            raise RuntimeError("storage unavailable")

    callbacks = {None: None, "record": record, "fail": fail}
    references = [AIImagePart(**given) for given in request["reference_images"]] or None
    mask = AIImagePart(**request["mask"]) if request["mask"] else None
    options = ImageOptions(**request["options"]) if request["options"] is not None else None
    asked = {"size": request["size"], "n": request["n"], "reference_images": references}
    written: dict[str, Any]
    try:
        if call == IMAGE_GENERATE:
            results = await provider.generate(request["prompt"], **asked)
        else:
            callback = callbacks[request["progress"]]
            results = await provider.generate_with_options(
                request["prompt"], **asked, options=options, mask=mask, on_progress=callback
            )
        written = {"results": [result.model_dump(mode="json") for result in results]}
    except Exception as failed:
        written = {"error": image_error_form(failed)}
    if request["progress"] is not None:
        written["progress"] = told
    return written


class Measures:
    """The telemetry a transport channel hands its provider
    (``provider._telemetry``), keeping each measure the provider writes: its
    name, unit and attributes. Its value, a duration, differs at each run and
    is left out."""

    def __init__(self) -> None:
        self.written: list[dict[str, Any]] = []

    def record_metric(
        self,
        name: str,
        value: float,
        *,
        unit: str = "",
        attributes: dict[str, Any] | None = None,
    ) -> None:
        self.written.append({"name": name, "unit": unit, "attributes": attributes or {}})


CONTENT = pydantic.TypeAdapter(EventContent)


def delivered_event(content: dict[str, Any]) -> RoomEvent:
    """The event a room delivers to a transport channel, an email or an SMS
    channel: an agent's message of ``content``."""
    source = EventSource(channel_id="agent", channel_type=ChannelType.AI)
    return RoomEvent(room_id="room-1", source=source, content=CONTENT.validate_python(content))


# A transport provider's send of the event a room delivers, the rest of its
# arguments taken from the case's request.
Send = Callable[[RoomEvent], Awaitable[ProviderResult]]


async def send_outcome(provider: Any, send: Send, content: dict[str, Any]) -> dict[str, Any]:
    """What ``send`` of a transport provider returns for the event of
    ``content``, or the error it raised, and the measures it wrote on the
    telemetry it was handed."""
    measures = Measures()
    provider._telemetry = measures
    event = delivered_event(content)
    written: dict[str, Any]
    try:
        result = await send(event)
        written = {"result": result.model_dump(mode="json")}
    except Exception as failed:
        written = {"error": error_form(failed)}
    written["measures"] = measures.written
    return written


async def email_outcome(provider: EmailProvider, request: dict[str, Any]) -> dict[str, Any]:
    """What ``send`` of an email provider gives for ``request``: its content,
    ``to``, ``from_`` and ``subject``."""

    def send(event: RoomEvent) -> Awaitable[ProviderResult]:
        return provider.send(
            event, request["to"], from_=request["from_"], subject=request["subject"]
        )

    return await send_outcome(provider, send, request["content"])


async def sms_outcome(provider: SMSProvider, request: dict[str, Any]) -> dict[str, Any]:
    """What ``send`` of an SMS provider gives for ``request``: its content,
    ``to`` and ``from_``."""

    def send(event: RoomEvent) -> Awaitable[ProviderResult]:
        return provider.send(event, request["to"], from_=request["from_"])

    return await send_outcome(provider, send, request["content"])


async def send_case(
    case: Case,
    wire: Wire,
    construct: Callable[[], Any],
    outcome: Callable[[Any, dict[str, Any]], Awaitable[dict[str, Any]]],
) -> dict[str, Any]:
    """One case of a transport provider, as the fixture writes it: the
    provider ``construct`` builds, its client sending through ``wire``, or
    the error its configuration raised; then what its send gave, as
    ``outcome`` writes it. An error is compared as ``compare`` says: no
    provider reproduces Python's classes, and a configuration refused
    (``configuration``) replays as Python's when it is refused in words
    Python's hold."""
    compare: dict[str, Any] | None = None
    try:
        provider = built_on(wire, construct)
    except Exception as failed:
        expected: dict[str, Any] = {"error": error_form(failed), "measures": []}
        compare = {"exactly": [], "message": "configuration"}
    else:
        try:
            expected = await outcome(provider, case.request)
        finally:
            await provider.close()
        if "error" in expected:
            compare = {"exactly": [], "message": "python"}
    wire.all_asked_for()
    turn: dict[str, Any] = {"request": case.request, "exchanges": wire.exchanges}
    turn["expected"] = expected
    if compare is not None:
        turn["compare"] = compare
    return case_form(case, {}, [turn])


async def email_case(
    case: Case, wire: Wire, construct: Callable[[], EmailProvider]
) -> dict[str, Any]:
    """One case of an email provider, as ``send_case`` writes it."""
    return await send_case(case, wire, construct, email_outcome)


async def sms_case(case: Case, wire: Wire, construct: Callable[[], SMSProvider]) -> dict[str, Any]:
    """One case of an SMS provider, as ``send_case`` writes it."""
    return await send_case(case, wire, construct, sms_outcome)


async def rcs_outcome(provider: RCSProvider, request: dict[str, Any]) -> dict[str, Any]:
    """What ``send`` of an RCS provider gives for ``request``: its content,
    ``to`` and ``fallback``; the result dumped whole, ``channel_used`` and
    ``fallback`` among it."""

    def send(event: RoomEvent) -> Awaitable[ProviderResult]:
        return provider.send(event, request["to"], fallback=request["fallback"])

    return await send_outcome(provider, send, request["content"])


async def capability_outcome(provider: RCSProvider, request: dict[str, Any]) -> dict[str, Any]:
    """What ``check_capability`` of an RCS provider answers for the number
    ``request`` names, or the error it raised, and the measures it wrote on
    the telemetry it was handed."""
    measures = Measures()
    provider._telemetry = measures  # type: ignore[attr-defined]
    written: dict[str, Any]
    try:
        answered = await provider.check_capability(request["phone_number"])
    except Exception as failed:
        written = {"error": error_form(failed)}
    else:
        if not isinstance(answered, bool):
            raise AssertionError(f"check_capability answered {answered!r}")
        written = {"result": answered}
    written["measures"] = measures.written
    return written


async def rcs_case(case: Case, wire: Wire, construct: Callable[[], RCSProvider]) -> dict[str, Any]:
    """One case of an RCS provider, as ``send_case`` writes it: a send, or a
    check of a number's capability."""
    outcomes = {RCS_SEND: rcs_outcome, RCS_CAPABILITY: capability_outcome}
    return await send_case(case, wire, construct, outcomes[case.call])


def built_on(wire: Wire, construct: Callable[[], Any]) -> Any:
    """What ``construct`` builds, every ``AsyncClient`` of ``wire.http`` (httpx
    or httpx2, the module the provider's client is of) it makes sending
    through ``wire``, in place of any transport it gives the client (RoomKit's
    webhook provider passes its own, ``None`` by default), with the rest of
    what it gives the client kept."""
    http = wire.http
    made = http.AsyncClient

    def client(*args: Any, **kwargs: Any) -> Any:
        return made(*args, **{**kwargs, "transport": http.MockTransport(wire)})

    http.AsyncClient = client
    try:
        return construct()
    finally:
        http.AsyncClient = made


def texts_in(value: Any) -> list[str]:
    """Every text ``value`` holds, itself included."""
    if isinstance(value, str):
        return [value]
    if isinstance(value, dict):
        return [found for item in value.values() for found in texts_in(item)]
    if isinstance(value, list):
        return [found for item in value for found in texts_in(item)]
    return []


def data_lines(replies: Iterable[Reply]) -> list[str]:
    """What each ``data`` line of the streams among ``replies`` holds."""
    held: list[str] = []
    for reply in replies:
        sent = b"".join(read_bytes(chunk) for chunk in reply.chunks or [])
        for line in sent.decode("utf-8", errors="replace").splitlines():
            held.append(line.removeprefix("data:"))
    return held


def answered_texts(replies: Iterable[Reply]) -> list[str]:
    """Every text the fake sent with ``replies``: a text body stripped, each
    text of a JSON body, and each text of the JSON a stream's ``data`` lines
    hold."""
    texts: list[str] = []
    for reply in replies:
        if reply.failure is not None:
            continue
        if reply.chunks is not None:
            texts += [text for line in data_lines([reply]) for text in texts_of_json(line)]
        elif reply.text is not None:
            texts.append(reply.text.strip())
        else:
            texts += texts_in(reply.body)
    return [text for text in texts if text]


def texts_of_json(line: str) -> list[str]:
    """Every text of the JSON ``line`` is, none when it is no JSON."""
    try:
        return texts_in(json.loads(line))
    except ValueError:
        return []


def comparison(
    expected: dict[str, Any], words: Callable[[dict[str, Any]], str]
) -> dict[str, Any] | None:
    """How a replay compares the failure of ``expected``, when it failed:
    ``words`` says whose words the error's message holds."""
    error = expected.get("error")
    if error is None:
        return None
    if "provider" not in error:
        return {"exactly": [], "message": words(error)}
    reason = ["reason"] if "reason" in error else []
    given = [key for key in ("events", "text") if key in expected]
    return {"exactly": [*EXACT, *reason, *given], "message": words(error)}


def ids_in(value: Any) -> list[str]:
    """Every ``id`` of ``value``, in order."""
    if isinstance(value, dict):
        own = [value["id"]] if isinstance(value.get("id"), str) else []
        return own + [found for item in value.values() for found in ids_in(item)]
    if isinstance(value, list):
        return [found for item in value for found in ids_in(item)]
    return []


# -- How a case is written --------------------------------------------------------------


def turn_form(
    given: dict[str, Any],
    context: AIContext,
    wire: Wire,
    expected: dict[str, Any],
    words: Callable[[dict[str, Any]], str],
    minted: MintedIds,
) -> dict[str, Any]:
    """One call of a case as the fixture writes it: the request ``given``
    as ``context`` dumps it, what was exchanged, and what the call gave."""
    wire.all_asked_for()
    written: dict[str, Any] = {"request": context.model_dump(mode="json", include=REQUEST_FIELDS)}
    if "api_key" in given.get("metadata", {}):
        written["request_api_key"] = given["metadata"]["api_key"]
    written["exchanges"] = wire.exchanges
    written["expected"] = expected
    compare = comparison(expected, words)
    if compare is not None:
        written["compare"] = compare
    drawn = [found for found in ids_in(expected) if found.rpartition("_")[2] in minted.drawn]
    if drawn:
        written["minted_call_ids"] = list(dict.fromkeys(drawn))
    return written


def case_form(case: Case, told: dict[str, Any], turns: list[dict[str, Any]]) -> dict[str, Any]:
    """One case as the fixture writes it. ``told`` is what the provider says
    of itself, a member it leaves ``None`` left out; ``turns`` are the calls
    made before the case's own, then its own."""
    written: dict[str, Any] = {"name": case.name, "kinds": sorted(case.kinds), "call": case.call}
    for member in ("note", "sdk", "questioned"):
        if getattr(case, member):
            written[member] = getattr(case, member)
    written["config"] = case.config
    written.update({name: value for name, value in told.items() if value is not None})
    if turns[:-1]:
        written["before"] = turns[:-1]
    return {**written, **turns[-1]}


# -- How the fixture is put together ------------------------------------------------------


def prepare(sdk: ModuleType, variables: str) -> None:
    """Make a run say the same whatever the machine: the provider's warnings
    left out, the environment variables an SDK reads in place of what its
    client is given removed (those that start with ``variables``), and the
    clock of ``sdk``, the SDK's module that reads it, stopped."""
    # A warning the provider logs once is no part of what a case returns.
    logging.getLogger("roomkit").setLevel(logging.ERROR)
    for name in [name for name in os.environ if name.startswith(variables)]:
        del os.environ[name]
    sdk.time = Clock()


def unique_names(cases: list[Case]) -> None:
    names = [case.name for case in cases]
    if len(set(names)) != len(names):
        raise AssertionError("two cases share a name")


def version_of(package: ModuleType) -> str:
    """The version of ``package``: its ``__version__``, or, for a package
    that has none (mistralai, ollama), the one its installed distribution
    names."""
    version = getattr(package, "__version__", None)
    return version if version is not None else importlib.metadata.version(package.__name__)


def fixture_of(
    generator: str,
    sdk: ModuleType,
    notes: dict[str, str],
    cases: list[dict[str, Any]],
    http: ModuleType = httpx2,
    pinned: dict[str, Any] | None = None,
) -> dict[str, Any]:
    """The fixture: where it comes from, its notes, and its cases. ``sdk``
    is the package of the vendor's SDK, ``http`` the HTTP module it runs
    on, ``pinned`` the environment it ran in (``capture_pins.pins_header``)."""
    commit, dirty = roomkit_source()
    return {
        "generator": generator,
        "roomkit_version": roomkit.__version__,
        "roomkit_commit": commit,
        "roomkit_dirty": dirty,
        f"{sdk.__name__}_version": version_of(sdk),
        "pydantic_version": pydantic.__version__,
        f"{http.__name__}_version": http.__version__,
        "python_version": platform.python_version(),
        "clock": CLOCK,
        "notes": notes,
        "questioned": [case["name"] for case in cases if "questioned" in case],
        **(pinned or {}),
        "cases": cases,
    }


def keys_stay_apart(text: str, request_keys: Iterable[str]) -> None:
    """Refuse a fixture that writes a request's key outside ``request_api_key``."""
    for key in request_keys:
        if key in text.replace(f'"request_api_key": "{key}"', ""):
            raise AssertionError("a request's key is written outside request_api_key")


def write(
    path: Path,
    repository: Path,
    fixture: dict[str, Any],
    sdk: ModuleType,
    request_keys: Iterable[str] = (REQUEST_KEY,),
    http: ModuleType = httpx2,
) -> None:
    """Write ``fixture`` at ``path``, and say what was written."""
    # A number JSON does not name must not reach the fixture.
    text = json.dumps(fixture, indent=1, allow_nan=False)
    keys_stay_apart(text, request_keys)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text + "\n", encoding="utf-8")
    cases = fixture["cases"]
    failed = sum("error" in case["expected"] for case in cases)
    print(
        f"Wrote {path.relative_to(repository)}: {len(cases)} cases, {failed} that fail, "
        f"{len(fixture['questioned'])} questioned, from roomkit {roomkit.__version__}, "
        f"{sdk.__name__} {version_of(sdk)}, {http.__name__} {http.__version__}, "
        f"Python {platform.python_version()}"
    )


async def messenger_outcome(provider: MessengerProvider, request: dict[str, Any]) -> dict[str, Any]:
    """What ``send`` of a Messenger provider gives for ``request``: its
    content and ``to``."""

    def send(event: RoomEvent) -> Awaitable[ProviderResult]:
        return provider.send(event, request["to"])

    return await send_outcome(provider, send, request["content"])


async def messenger_case(
    case: Case, wire: Wire, construct: Callable[[], MessengerProvider]
) -> dict[str, Any]:
    """One case of a Messenger provider, as ``send_case`` writes it."""
    return await send_case(case, wire, construct, messenger_outcome)

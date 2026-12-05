"""The replay of a Telegram provider's recorded cases through the Python
package: what the package's Telegram provider sent and gave for each call
(a send, or a method of the Bot API), what its secret-token check decided,
what its webhook reader and its other readers made of a payload, and where
that differs from what RoomKit's own provider did.

A call is asked as RoomKit's ``TelegramChannel`` (a send) or a host (a
method) asks it and compared as an SMS send is (``sms_replay``); a
signature case and a webhook's case are compared as an SMS provider's are,
member by member, in the Rust replay's words.
"""

from __future__ import annotations

import copy
import json
from collections import Counter
from dataclasses import dataclass, field
from types import ModuleType
from typing import Any

from email_replay import Measures, Replayed, _event
from fake_endpoint import Fake
from pydantic import BaseModel, ValidationError
from replay_cases import ROOT, SHORT_TIMEOUTS, port_of, reply_of, set_apart
from roomkit.models.event import LocationContent, TextContent
from roomkit.providers.ai import ProviderError
from roomkit_providers import _native
from sms_replay import differences_of_a_send, failed, judged, payload_of, secrets_of


@dataclass(frozen=True)
class TelegramReplays:
    """A Telegram provider the replay drives, as its test module states
    it."""

    # The name the native module holds the provider under, among Telegram
    # vendors, and the crate whose fixtures it replays.
    vendor: str
    provider: type
    config: type[BaseModel]
    # The vendor's module of the package, which holds its reader.
    module: ModuleType
    # The cases given otherwise than Python, by fixture, with the start of
    # each difference stated.
    sends: dict[str, list[str]] = field(default_factory=dict)
    signatures: dict[str, list[str]] = field(default_factory=dict)
    webhooks: dict[str, list[str]] = field(default_factory=dict)
    clock: float | None = None

    def fixture(self, kind: str = "") -> dict[str, Any]:
        """The fixture of `kind`: the sends, ``signature`` or ``inbound``."""
        crate = ROOT / "crates/roomkit-providers-telegram/tests/fixtures"
        suffix = f"_{kind}" if kind else ""
        path = crate / f"python_telegram{suffix}_cases.json"
        return json.loads(path.read_text(encoding="utf-8"))


async def replay_send(replays: TelegramReplays, case: dict[str, Any], fake: Fake) -> Replayed:
    """Replays the call `case`: its provider built from its configuration,
    its requests sent to `fake`, which answers with the case's exchanges."""
    config = dict(case["config"])
    short = SHORT_TIMEOUTS.get(set_apart(case))
    if short is not None:
        config["timeout"] = short
    key = config.get(replays.config._key)  # type: ignore[attr-defined]
    replayed = Replayed(key=key or "")
    try:
        provider = replays.provider(replays.config(**config))
    except (ValidationError, ValueError, ProviderError) as error:
        replayed.unbuilt = error
        return replayed
    built = provider._config
    provider._native = _native._telegram_replaying(
        replays.vendor, built.model_dump_json(), secrets_of(built), "127.0.0.1", port_of(case, fake)
    )
    measures = Measures()
    provider._telemetry = measures
    fake.answer(*(reply_of(exchange["response"]) for exchange in case["exchanges"]))
    asked = case["request"]
    try:
        replayed.result = await called(provider, asked)
    except ProviderError as error:
        replayed.error = error
    replayed.measures = measures.written
    await provider.close()
    del provider
    await fake.served()
    replayed.seen = list(fake.seen)
    return replayed


async def called(provider: Any, asked: dict[str, Any]) -> Any:
    """What the provider's method the request names gave, as the capture
    writes it."""
    arguments = {key: value for key, value in asked.items() if key != "method"}
    method = asked["method"]
    if method == "send":
        event = _event(asked["content"])
        # A delivery's retry sends the same event again.
        if asked.get("twice"):
            await provider.send(event, asked["to"])
        result = await provider.send(event, asked["to"])
        return result.model_dump(mode="json")
    if method == "get_file":
        return {"file_path": await provider.get_file(**arguments)}
    if method == "download_file":
        content = await provider.download_file(**arguments)
        return {"content": None if content is None else list(content)}
    if method == "set_webhook":
        then_verify = arguments.pop("then_verify")
        set_ = (await provider.set_webhook(**arguments)).model_dump(mode="json")
        if then_verify is None:
            return set_
        try:
            verified_: Any = provider.verify_signature(b"{}", then_verify)
        except Exception as error:
            verified_ = {"error": str(error)}
        return {"set": set_, "verified": verified_}
    return (await getattr(provider, method)(**arguments)).model_dump(mode="json")


async def every_send(replays: TelegramReplays) -> tuple[dict[str, int], list[str]]:
    """Replays every send case on one fake: how many replay as Python or as
    the Rust replay names them, and what is wrong, case by case."""
    counts: Counter[str] = Counter()
    wrong: list[str] = []
    async with Fake() as fake:
        for case in replays.fixture()["cases"]:
            replayed = await replay_send(replays, copy.deepcopy(case), fake)
            judged(
                case["name"], differences_of_a_send(case, replayed), replays.sends, counts, wrong
            )
    return dict(counts), wrong


def verified(replays: TelegramReplays, case: dict[str, Any]) -> dict[str, Any]:
    """What the package's ``verify_signature(payload, signature)`` decides of
    a signature case's request."""
    provider = replays.provider(replays.config(**case["config"]))
    signed = case["request"]
    try:
        return {"result": provider.verify_signature(payload_of(signed), signed["signature"])}
    except Exception as error:
        return failed(error)


def received(replays: TelegramReplays, case: dict[str, Any]) -> dict[str, Any]:
    """What the package's reader makes of an inbound case's payload, as the
    fixture writes it: the messages, or the failure."""
    asked = case["request"]
    reader = replays.module.parse_telegram_webhook
    try:
        read = reader(asked["payload"], asked["channel_id"])
    except Exception as error:
        return {"parse": failed(error)}
    return {"parse": {"messages": [message.model_dump(mode="json") for message in read]}}


def form(value: Any) -> Any:
    """A reader's answer as the capture writes it."""
    if value is None or isinstance(value, (bool, int, float, str)):
        return value
    if isinstance(value, dict):
        return {key: form(item) for key, item in value.items()}
    if isinstance(value, list):
        return [form(item) for item in value]
    if isinstance(value, BaseModel):
        return value.model_dump(mode="json")
    return {name: form(getattr(value, name)) for name in value.__dataclass_fields__}


def every_reader(replays: TelegramReplays) -> list[str]:
    """Each reader case asked of the package's reader: what differs from
    Python's answer."""
    wrong = []
    for case in replays.fixture("reader")["cases"]:
        function = getattr(replays.module, case["call"])
        answer = function(**case["request"])
        given = form(answer)
        if given != case["expected"]["result"]:
            wrong.append(f"{case['name']}: python {case['expected']['result']}, given {given}")
        # The capture writes a content as its fields: that it is RoomKit's
        # own content, as Python's reader gives it, is told apart here.
        content = getattr(answer, "content", None)
        if content is not None and not isinstance(content, TextContent | LocationContent):
            wrong.append(f"{case['name']}: the content is a {type(content).__name__}")
    return wrong

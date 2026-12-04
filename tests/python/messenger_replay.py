"""The replay of a Messenger provider's recorded cases through the Python
package: what the package's Messenger provider sent and gave, what its
signature check decided, and what its webhook reader made of a payload,
and where that differs from what RoomKit's own provider did.

A send case is asked as RoomKit's ``MessengerChannel`` asks it and compared
as an SMS send is (``sms_replay``); a signature case and a webhook's case
are compared as an SMS provider's are, member by member, in the Rust
replay's words.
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
from roomkit.providers.ai import ProviderError
from roomkit_providers import _native
from sms_replay import differences_of_a_send, failed, judged, payload_of, secrets_of


@dataclass(frozen=True)
class MessengerReplays:
    """A Messenger provider the replay drives, as its test module states
    it."""

    # The name the native module holds the provider under, among Messenger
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
        crate = ROOT / "crates/roomkit-providers-messenger/tests/fixtures"
        suffix = f"_{kind}" if kind else ""
        path = crate / f"python_messenger{suffix}_cases.json"
        return json.loads(path.read_text(encoding="utf-8"))


async def replay_send(replays: MessengerReplays, case: dict[str, Any], fake: Fake) -> Replayed:
    """Replays the send `case`: its provider built from its configuration,
    its request sent to `fake`, which answers with the case's exchanges."""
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
    provider._native = _native._messenger_replaying(
        replays.vendor, built.model_dump_json(), secrets_of(built), "127.0.0.1", port_of(case, fake)
    )
    measures = Measures()
    provider._telemetry = measures
    fake.answer(*(reply_of(exchange["response"]) for exchange in case["exchanges"]))
    asked = case["request"]
    try:
        result = await provider.send(_event(asked["content"]), asked["to"])
        replayed.result = result.model_dump(mode="json")
    except ProviderError as error:
        replayed.error = error
    replayed.measures = measures.written
    await provider.close()
    del provider
    await fake.served()
    replayed.seen = list(fake.seen)
    return replayed


async def every_send(replays: MessengerReplays) -> tuple[dict[str, int], list[str]]:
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


def verified(replays: MessengerReplays, case: dict[str, Any]) -> dict[str, Any]:
    """What the package's ``verify_signature(payload, signature)`` decides of
    a signature case's request."""
    provider = replays.provider(replays.config(**case["config"]))
    signed = case["request"]
    try:
        return {"result": provider.verify_signature(payload_of(signed), signed["signature"])}
    except Exception as error:
        return failed(error)


def received(replays: MessengerReplays, case: dict[str, Any]) -> dict[str, Any]:
    """What the package's reader makes of an inbound case's payload, as the
    fixture writes it: the messages, or the failure."""
    asked = case["request"]
    reader = replays.module.parse_messenger_webhook
    try:
        read = reader(asked["payload"], asked["channel_id"])
    except Exception as error:
        return {"parse": failed(error)}
    return {"parse": {"messages": [message.model_dump(mode="json") for message in read]}}

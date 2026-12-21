"""The replay of an HTTP webhook provider's recorded cases through the
Python package: what the package's provider sent and gave, and what its
webhook reader made of a payload, and where that differs from what
RoomKit's own provider did.

A send case is asked as RoomKit's ``HTTPChannel`` asks it, the event's
metadata the case's, and compared as an SMS send is (``sms_replay``); a
webhook's case is compared as an SMS provider's is, member by member, in
the Rust replay's words.

A configuration's URL is checked as the capture checked it: its name
resolved from the table the fixture holds (``notes.answers``), in place of
the system's resolver, which a replay never asks.
"""

from __future__ import annotations

import copy
import json
from collections import Counter
from collections.abc import Iterator
from contextlib import contextmanager
from dataclasses import dataclass, field
from types import ModuleType
from typing import Any
from unittest.mock import patch

from email_replay import Measures, Replayed, _event
from fake_endpoint import Fake
from pydantic import BaseModel, ValidationError
from replay_cases import ROOT, SHORT_TIMEOUTS, port_of, reply_of, set_apart
from roomkit.models.event import RoomEvent
from roomkit.providers.ai import ProviderError
from roomkit_providers import _native
from sms_replay import differences_of_a_send, failed, judged


@dataclass(frozen=True)
class HttpReplays:
    """An HTTP provider the replay drives, as its test module states it."""

    # The name the native module holds the provider under, among HTTP
    # vendors, which the name of its crate and of its fixtures end with.
    vendor: str
    provider: type
    config: type[BaseModel]
    # The vendor's module of the package, which holds its reader.
    module: ModuleType
    # The cases given otherwise than Python, by fixture, with the start of
    # each difference stated.
    sends: dict[str, list[str]] = field(default_factory=dict)
    webhooks: dict[str, list[str]] = field(default_factory=dict)

    def fixture(self, kind: str = "") -> dict[str, Any]:
        """The fixture of `kind`: the sends, or ``inbound``."""
        crate = ROOT / f"crates/roomkit-providers-{self.vendor}/tests/fixtures"
        suffix = f"_{kind}" if kind else ""
        path = crate / f"python_{self.vendor}{suffix}_cases.json"
        return json.loads(path.read_text(encoding="utf-8"))

    def answers(self) -> str:
        """What the capture's resolver gave each name, as JSON."""
        return json.dumps(self.fixture()["notes"]["answers"])


@contextmanager
def replaying(replays: HttpReplays, port: int) -> Iterator[None]:
    """While it lasts, a configuration of the package checks its URL with
    the names resolved from the capture's table, and a provider is built
    the same way, sending to the local fake at `port`."""
    answers = replays.answers()

    def form(vendor: str, config_json: str) -> str:
        return _native._http_config_form_replaying(vendor, config_json, answers)

    def provider(
        vendor: str, config_json: str, secrets: Any, transport: bool = False
    ) -> _native._HTTPProvider:
        assert not transport
        return _native._http_replaying(vendor, config_json, secrets, answers, "127.0.0.1", port)

    with (
        patch.object(_native, "http_config_form", form),
        patch.object(_native, "http_provider", provider),
    ):
        yield


def event_of(asked: dict[str, Any]) -> RoomEvent:
    """The event a send case hands the provider: an agent's message of the
    case's content and metadata in room-1, as the capture builds it."""
    return _event(asked["content"]).model_copy(update={"metadata": asked["metadata"]})


async def replay_send(replays: HttpReplays, case: dict[str, Any], fake: Fake) -> Replayed:
    """Replays the send `case`: its provider built from its configuration,
    its request sent to `fake`, which answers with the case's exchanges."""
    config = dict(case["config"])
    short = SHORT_TIMEOUTS.get(set_apart(case))
    if short is not None:
        config["timeout"] = short
    replayed = Replayed(key=config.get("secret") or "")
    try:
        with replaying(replays, port_of(case, fake)):
            provider = replays.provider(replays.config(**config))
    except (ValidationError, ValueError, ProviderError) as error:
        replayed.unbuilt = error
        return replayed
    measures = Measures()
    provider._telemetry = measures
    fake.answer(*(reply_of(exchange["response"]) for exchange in case["exchanges"]))
    asked = case["request"]
    try:
        result = await provider.send(event_of(asked), asked["to"])
        replayed.result = result.model_dump(mode="json")
    except ProviderError as error:
        replayed.error = error
    replayed.measures = measures.written
    await provider.close()
    del provider
    await fake.served()
    replayed.seen = list(fake.seen)
    return replayed


async def every_send(replays: HttpReplays) -> tuple[dict[str, int], list[str]]:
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


def received(replays: HttpReplays, case: dict[str, Any]) -> dict[str, Any]:
    """What the package's reader makes of an inbound case's payload, as the
    fixture writes it: the message, or the failure."""
    asked = case["request"]
    reader = replays.module.parse_http_webhook
    try:
        read = reader(asked["payload"], asked["channel_id"])
    except Exception as error:
        return {"parse": failed(error)}
    return {"parse": {"message": read.model_dump(mode="json")}}

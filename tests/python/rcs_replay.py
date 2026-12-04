"""The replay of an RCS provider's recorded cases through the Python
package: what the package's RCS provider sent and gave, what its check of a
number answered, what its signature check decided, and what its webhook
reader made of a payload, and where that differs from what RoomKit's own
provider did.

A send case is asked as RoomKit's ``RCSChannel`` asks it, a capability case
as a host asks ``check_capability``; both are compared as an SMS send is
(``sms_replay``): the requests, the result, the measures, and an error no
provider reproduces. A signature case and a webhook's case are compared as
an SMS provider's are, member by member, in the Rust replay's words.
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
from sms_replay import differences_of_a_send, judged, parsed, secrets_of


@dataclass(frozen=True)
class RcsReplays:
    """An RCS provider the replay drives, as its test module states it."""

    # The name the native module holds the provider under, among RCS
    # vendors, which the name of its crate ends with.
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
    # The clock a signature check that reads one is stopped at, in seconds
    # since 1970: the fixture's.
    clock: float | None = None

    def fixture(self, kind: str = "") -> dict[str, Any]:
        """The fixture of `kind`: the sends, ``signature`` or ``inbound``."""
        crate = ROOT / f"crates/roomkit-providers-{self.vendor}/tests/fixtures"
        suffix = f"_{kind}" if kind else ""
        path = crate / f"python_{self.vendor}_rcs{suffix}_cases.json"
        return json.loads(path.read_text(encoding="utf-8"))


async def replay_call(replays: RcsReplays, case: dict[str, Any], fake: Fake) -> Replayed:
    """Replays the send or capability `case`: its provider built from its
    configuration, its request sent to `fake`, which answers with the
    case's exchanges."""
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
    port = port_of(case, fake)
    provider._native = _native._rcs_replaying(
        replays.vendor, built.model_dump_json(), secrets_of(built), "{}", "127.0.0.1", port
    )
    measures = Measures()
    provider._telemetry = measures
    fake.answer(*(reply_of(exchange["response"]) for exchange in case["exchanges"]))
    asked = case["request"]
    try:
        if case["call"] == "rcs_check_capability":
            replayed.result = await provider.check_capability(asked["phone_number"])
        else:
            event = _event(asked["content"])
            result = await provider.send(event, asked["to"], fallback=asked["fallback"])
            replayed.result = result.model_dump(mode="json")
    except ProviderError as error:
        replayed.error = error
    replayed.measures = measures.written
    await provider.close()
    del provider
    await fake.served()
    replayed.seen = list(fake.seen)
    return replayed


async def every_call(replays: RcsReplays) -> tuple[dict[str, int], list[str]]:
    """Replays every send and capability case on one fake: how many replay
    as Python or as the Rust replay names them, and what is wrong, case by
    case."""
    counts: Counter[str] = Counter()
    wrong: list[str] = []
    async with Fake() as fake:
        for case in replays.fixture()["cases"]:
            replayed = await replay_call(replays, copy.deepcopy(case), fake)
            judged(
                case["name"], differences_of_a_send(case, replayed), replays.sends, counts, wrong
            )
    return dict(counts), wrong


def received(replays: RcsReplays, case: dict[str, Any]) -> dict[str, Any]:
    """What the package's reader makes of an inbound case's payload, as the
    fixture writes it: strict, and not where the fixture reads both."""
    asked = case["request"]
    payload, channel_id = asked["payload"], asked["channel_id"]
    reader = getattr(replays.module, f"parse_{replays.vendor}_rcs_webhook")
    given = {"parse": parsed(lambda: reader(payload, channel_id))}
    if "parse_not_strict" in case["expected"]:
        given["parse_not_strict"] = parsed(lambda: reader(payload, channel_id, strict=False))
    return given

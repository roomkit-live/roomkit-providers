"""The replay of an email provider's recorded cases through the Python
package: what the package's email provider sent and gave, and where that
differs from what RoomKit's own provider did.

A case is asked as RoomKit's ``EmailChannel`` asks it: its configuration is
the package's, the call RoomKit's ``send(event, to, from_, subject)``, under a
telemetry that records each measure the send writes; what the provider gives
is RoomKit's ``ProviderResult``, written back in the JSON form the fixture
holds, and an error RoomKit's own exception.

The comparison is the Rust replay's (``harness::email`` of
``crates/roomkit-providers-client``), in its words: the requests, the
result, the measures, and an error no provider reproduces.
"""

from __future__ import annotations

import copy
import json
from collections import Counter
from dataclasses import dataclass, field
from typing import Any

from fake_endpoint import Fake, Seen
from pydantic import BaseModel, TypeAdapter, ValidationError
from replay_cases import (
    ROOT,
    SHORT_TIMEOUTS,
    _requests_differ,
    _text,
    port_of,
    reply_of,
    set_apart,
)
from roomkit.models.enums import ChannelType
from roomkit.models.event import EventContent, EventSource, RoomEvent
from roomkit.providers.ai import ProviderError
from roomkit_providers import _native

_CONTENT: TypeAdapter[Any] = TypeAdapter(EventContent)


@dataclass(frozen=True)
class EmailReplays:
    """An email provider the replay drives, as its test module states it."""

    # The name the native module holds the provider under, among email
    # vendors, which the name of its crate ends with.
    vendor: str
    provider: type
    config: type[BaseModel]
    # The cases the Rust replay names, with the start of each difference
    # it states.
    named: dict[str, list[str]] = field(default_factory=dict)

    def fixture(self) -> dict[str, Any]:
        crate = ROOT / f"crates/roomkit-providers-{self.vendor}/tests/fixtures"
        path = crate / f"python_{self.vendor}_email_cases.json"
        return json.loads(path.read_text(encoding="utf-8"))


class Measures:
    """The telemetry RoomKit's channel hands its provider: each measure the
    provider writes, its name, unit and attributes."""

    def __init__(self) -> None:
        self.written: list[dict[str, Any]] = []

    def record_metric(
        self, name: str, value: float, *, unit: str = "", attributes: Any = None
    ) -> None:
        self.written.append({"name": name, "unit": unit, "attributes": attributes or {}})


@dataclass
class Replayed:
    """What replaying an email case gave."""

    key: str = ""
    unbuilt: Exception | None = None
    result: Any = None
    error: Exception | None = None
    measures: list[dict[str, Any]] = field(default_factory=list)
    seen: list[Seen] = field(default_factory=list)
    # As the shared request comparison reads a call.
    request_key: str | None = None


def _event(content: dict[str, Any]) -> RoomEvent:
    """An agent's message of `content` in room-1, as the capture builds it."""
    source = EventSource(channel_id="agent", channel_type=ChannelType.AI)
    return RoomEvent(room_id="room-1", source=source, content=_CONTENT.validate_python(content))


async def replay(replays: EmailReplays, case: dict[str, Any], fake: Fake) -> Replayed:
    """Replays `case`: its provider built from its configuration, its
    request sent to `fake`, which answers with the case's exchanges."""
    config = dict(case["config"])
    # The Rust replay lets a silence's time pass on a clock it moves; here it
    # passes, so a case the fake goes silent in is given a short timeout.
    short = SHORT_TIMEOUTS.get(set_apart(case))
    if short is not None:
        config["timeout"] = short
    replayed = Replayed(key=config.get("api_key") or "")
    try:
        provider = replays.provider(replays.config(**config))
    except (ValidationError, ValueError, ProviderError) as error:
        replayed.unbuilt = error
        return replayed
    built = provider._config
    key = getattr(built, type(built)._key, None)
    provider._native = _native._email_replaying(
        replays.vendor, built.model_dump_json(), key, "127.0.0.1", port_of(case, fake)
    )
    measures = Measures()
    provider._telemetry = measures
    fake.answer(*(reply_of(exchange["response"]) for exchange in case["exchanges"]))
    asked = case["request"]
    try:
        result = await provider.send(
            _event(asked["content"]), asked["to"], from_=asked["from_"], subject=asked["subject"]
        )
        replayed.result = result.model_dump(mode="json")
    except ProviderError as error:
        replayed.error = error
    replayed.measures = measures.written
    await provider.close()
    del provider
    await fake.served()
    replayed.seen = list(fake.seen)
    return replayed


def _refused_as_python(case: dict[str, Any], unbuilt: Exception) -> bool:
    """Whether the configuration was refused in Python's words: the whole
    message of the ValueError its validator raised, as pydantic writes it."""
    failure = case["expected"].get("error") or {}
    configuration = (case.get("compare") or {}).get("message") == "configuration"
    if not configuration or case["exchanges"] or not isinstance(unbuilt, ValidationError):
        return False
    said = [error["msg"] for error in unbuilt.errors()]
    return bool(said) and all(f"{msg} [type=value_error" in failure.get("text", "") for msg in said)


def differences(case: dict[str, Any], replayed: Replayed) -> list[str]:
    """Every way `replayed` differs from what Python did of `case`."""
    if replayed.unbuilt is not None:
        if _refused_as_python(case, replayed.unbuilt):
            return []
        return [f"the provider is not built: {replayed.unbuilt}"]
    found: list[str] = []
    _requests_differ(case, replayed.key, replayed, found)  # type: ignore[arg-type]
    expected = case["expected"]
    if _text(replayed.measures) != _text(expected.get("measures")):
        found.append(f"the measures: {_text(replayed.measures)}")
    failure = expected.get("error")
    if replayed.error is None and failure is None:
        if _text(replayed.result) != _text(expected.get("result")):
            found.append(f"the result: {_text(replayed.result)}")
    elif replayed.error is None:
        found.append(f"a result where Python fails: {replayed.result}, not {failure['class']}")
    elif failure is None:
        found.append(f"a failure where Python answers: {replayed.error!r}")
    else:
        found.append(f"a {failure['class']} no provider reproduces")
    return found


async def every_case(replays: EmailReplays) -> tuple[dict[str, int], list[str]]:
    """Replays every case of the fixture on one fake. Gives how many cases
    replay as Python or as the Rust replay names them, and what is wrong,
    case by case."""
    counts: Counter[str] = Counter()
    wrong: list[str] = []
    async with Fake() as fake:
        for case in replays.fixture()["cases"]:
            replayed = await replay(replays, copy.deepcopy(case), fake)
            found = differences(case, replayed)
            stated = replays.named.get(case["name"])
            if stated is None:
                if found:
                    wrong.append(f"{case['name']}: {'; '.join(found)}")
                counts["as Python"] += 1
                continue
            as_stated = len(found) == len(stated) and all(
                difference.startswith(prefix)
                for difference, prefix in zip(found, stated, strict=True)
            )
            if not as_stated:
                wrong.append(f"{case['name']}: named as {stated}, differs as {found}")
            counts["named"] += 1
    return dict(counts), wrong


async def made_wrong(replays: EmailReplays, name: str, wrong: Any) -> list[str]:
    """What the replay says of the case `name` once `wrong` changed what was
    replayed: the case must first replay as Python."""
    case = next(case for case in replays.fixture()["cases"] if case["name"] == name)
    async with Fake() as fake:
        replayed = await replay(replays, copy.deepcopy(case), fake)
    found = differences(case, replayed)
    if found:
        raise AssertionError(f"{name} does not replay as Python: {found}")
    wrong(replayed)
    return differences(case, replayed)

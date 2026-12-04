"""The replay of an SMS provider's recorded cases through the Python
package: what the package's SMS provider sent and gave, what its signature
check decided, and what its webhook readers made of a payload, and where
that differs from what RoomKit's own provider did.

A send case is asked as RoomKit's ``SMSChannel`` asks it and compared as the
email replay compares one (``email_replay``): the requests, the result, the
measures, and an error no provider reproduces. A signature case and a
webhook's case are compared as the Rust replay compares them
(``harness::sms::webhook`` of ``crates/roomkit-providers-client``), member
by member, in its words: where Python raised, the package must fail.
"""

from __future__ import annotations

import asyncio
import base64
import copy
import dataclasses
import json
from collections import Counter
from dataclasses import dataclass, field
from types import ModuleType
from typing import Any

from email_replay import Measures, Replayed, _event
from email_replay import differences as send_differences
from fake_endpoint import Fake
from pydantic import BaseModel, SecretStr, ValidationError
from replay_cases import ROOT, SHORT_TIMEOUTS, port_of, reply_of, set_apart
from roomkit.models.delivery import InboundMessage
from roomkit.providers.ai import ProviderError
from roomkit.providers.sms import WebhookMeta
from roomkit_providers import _native
from roomkit_providers.sms import extract_sms_meta


@dataclass(frozen=True)
class SmsReplays:
    """An SMS provider the replay drives, as its test module states it."""

    # The name the native module holds the provider under, among SMS
    # vendors, which the name of its crate ends with.
    vendor: str
    provider: type
    config: type[BaseModel]
    # The vendor's module of the package, which holds its readers.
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
        path = crate / f"python_{self.vendor}_sms{suffix}_cases.json"
        return json.loads(path.read_text(encoding="utf-8"))


# -- Sends --------------------------------------------------------------------


def secrets_of(config: BaseModel) -> dict[str, Any]:
    """The secrets of `config`, by member: each that holds a ``SecretStr``,
    which crosses apart from the JSON form."""
    members = type(config).model_fields
    return {
        name: getattr(config, name)
        for name, member in members.items()
        if SecretStr in (member.annotation, *getattr(member.annotation, "__args__", ()))
    }


async def replay_send(replays: SmsReplays, case: dict[str, Any], fake: Fake) -> Replayed:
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
    secrets = secrets_of(built)
    provider._native = _native._sms_replaying(
        replays.vendor, built.model_dump_json(), secrets, "{}", "127.0.0.1", port_of(case, fake)
    )
    measures = Measures()
    provider._telemetry = measures
    fake.answer(*(reply_of(exchange["response"]) for exchange in case["exchanges"]))
    asked = case["request"]
    try:
        result = await provider.send(_event(asked["content"]), asked["to"], from_=asked["from_"])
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
    """Whether the configuration was refused in Python's words: each error
    pydantic wrote of it, its message and its type, a value's or a
    literal's."""
    failure = case["expected"].get("error") or {}
    configuration = (case.get("compare") or {}).get("message") == "configuration"
    if not configuration or case["exchanges"] or not isinstance(unbuilt, ValidationError):
        return False
    written = [f"{error['msg']} [type={error['type']}" for error in unbuilt.errors()]
    return bool(written) and all(said in failure.get("text", "") for said in written)


def differences_of_a_send(case: dict[str, Any], replayed: Replayed) -> list[str]:
    """Every way `replayed` differs from what Python did of the send
    `case`."""
    if replayed.unbuilt is not None and _refused_as_python(case, replayed.unbuilt):
        return []
    return send_differences(case, replayed)


# -- Signatures and webhooks --------------------------------------------------


def failed(error: BaseException) -> dict[str, Any]:
    """A failure, as the replay writes the package's: its words, under a
    member no Python form has."""
    return {"error": {"package": f"{type(error).__name__}: {error}"}}


def payload_of(signed: dict[str, Any]) -> bytes:
    """A webhook's body as a signature case writes it: its text, or its
    bytes in base64."""
    written = signed["payload"]
    if "text" in written:
        return written["text"].encode()
    return base64.b64decode(written["base64"])


def verified(replays: SmsReplays, case: dict[str, Any]) -> dict[str, Any]:
    """What the package's ``verify_signature`` decides of a signature
    case's request, its clock the fixture's for a check that reads one."""
    config = dict(case["config"])
    public_key = config.pop("public_key", None)
    built = replays.config(**config)
    provider = replays.provider(built, public_key) if public_key is not None else None
    provider = provider or replays.provider(built)
    signed = case["request"]
    asked = {"timestamp": signed.get("timestamp")}
    asked |= {name: signed[name] for name in ("url", "tolerance_seconds") if name in signed}
    payload, signature = payload_of(signed), signed.get("signature") or ""
    try:
        if replays.clock is None:
            decided = provider.verify_signature(payload, signature, **asked)
        else:
            stated = dict(type(provider)._verified_with.parameters)
            asked = {
                name: asked.get(name, parameter.default)
                for name, parameter in stated.items()
                if name not in ("self", "payload", "signature")
            }
            decided = provider._native._verify_signature_at(
                payload, signature, json.dumps(asked), replays.clock
            )
    except Exception as error:
        return failed(error)
    return {"result": decided}


def message_form(message: InboundMessage | None) -> dict[str, Any]:
    """A parsed message as the fixture writes it: ``message``, dumped as
    JSON, or ``buffered`` where the parser kept the payload for later."""
    if message is None:
        return {"buffered": True}
    return {"message": message.model_dump(mode="json")}


def parsed(read: Any) -> dict[str, Any]:
    """What a parser gave, as the fixture writes it, or its failure."""
    try:
        return message_form(read())
    except Exception as error:
        return failed(error)


def given(read: Any, form: Any) -> Any:
    """What `read` gave, as `form` writes it, or its failure."""
    try:
        value = read()
    except Exception as error:
        return failed(error)
    return form(value)


def read(meta: Any, channel_id: str) -> dict[str, Any]:
    """What a reader of RoomKit's ``WebhookMeta`` gave, as the fixture
    writes it: its fields, its two properties, what it converts to, each or
    its failure."""
    try:
        webhook: WebhookMeta = meta()
    except Exception as error:
        return failed(error)
    fields = {item.name: getattr(webhook, item.name) for item in dataclasses.fields(webhook)}
    stamp = webhook.timestamp
    fields["timestamp"] = None if stamp is None else stamp.isoformat()
    return {
        "fields": fields,
        "is_inbound": given(lambda: webhook.is_inbound, lambda value: value),
        "is_status": given(lambda: webhook.is_status, lambda value: value),
        "to_inbound": given(lambda: webhook.to_inbound(channel_id), message_form),
        "to_status": given(webhook.to_status, lambda s: {"status": s.model_dump(mode="json")}),
    }


def received(replays: SmsReplays, case: dict[str, Any]) -> dict[str, Any]:
    """What the package's readers make of an inbound case's payload, or of a
    case's steps, as the fixture writes it."""
    asked = case["request"]
    if case["call"] == "parse_inbound_steps":
        return {"steps": stepped(replays, case)}
    payload, channel_id = asked["payload"], asked["channel_id"]
    if case["call"] == "extract_sms_meta":
        return {"meta": read(lambda: extract_sms_meta(asked["provider"], payload), channel_id)}
    module = replays.module
    meta = getattr(module, f"extract_{replays.vendor}_meta")
    reader = getattr(module, f"parse_{replays.vendor}_webhook", None)
    if reader is None:
        # A provider that joins a split MMS parses with no event loop
        # running, as the fixture's case does.
        provider = replays.provider(replays.config(**case["config"]))
        parse = lambda: provider.parse_inbound(payload, channel_id)  # noqa: E731
    else:
        parse = lambda: reader(payload, channel_id)  # noqa: E731
    given = {"parse": parsed(parse), "meta": read(lambda: meta(payload), channel_id)}
    if "parse_not_strict" in case["expected"]:
        # A parser of a strict default, read without it too.
        given["parse_not_strict"] = parsed(lambda: reader(payload, channel_id, strict=False))
    return given


def stepped(replays: SmsReplays, case: dict[str, Any]) -> list[Any]:
    """What one provider gives of a case's steps, on one event loop: a step
    parsed before the loop runs is parsed outside it, and a wait of twice
    the timeout lets every timer the steps before it started run out."""
    provider = replays.provider(replays.config(**case["config"]))
    asked = case["request"]
    configured = asked["configure_mms"]
    handed: list[InboundMessage] = []
    timeout = 5.0
    if configured is not None:
        timeout = configured["timeout_seconds"]
        kind = configured["on_timeout"]

        async def keeps(message: InboundMessage) -> None:
            handed.append(message)

        callback = {"async": keeps, "sync": handed.append, None: None}[kind]
        provider.configure_mms(timeout_seconds=timeout, on_timeout=callback)
    steps = asked["steps"]
    before = [step for step in steps if step.get("running_loop") is False]
    given_steps = [
        parsed(lambda step=step: provider.parse_inbound(step["parse"], step["channel_id"]))
        for step in before
    ]

    async def run() -> None:
        for step in steps[len(before) :]:
            if "wait" in step:
                await asyncio.sleep(2 * timeout)
                given_steps.append(
                    {"handed": [message.model_dump(mode="json") for message in handed]}
                )
                handed.clear()
                continue
            given_steps.append(
                parsed(lambda step=step: provider.parse_inbound(step["parse"], step["channel_id"]))
            )

    asyncio.run(run())
    return given_steps


def _python_failed(value: Any) -> Any:
    """Python's error, where `value` is its form: ``{"error": {"class"...}}``."""
    if isinstance(value, dict) and list(value) == ["error"] and "class" in value["error"]:
        return value["error"]
    return None


def _package_failed(value: Any) -> Any:
    """The package's failure, where `value` is its form."""
    if isinstance(value, dict) and list(value) == ["error"] and "package" in value["error"]:
        return value["error"]["package"]
    return None


def differ(at: str, expected: Any, gave: Any, found: list[str]) -> None:
    """Every way `gave` differs from `expected`, Python's, at the path
    `at`, in the Rust replay's words."""
    python, package = _python_failed(expected), _package_failed(gave)
    if python is not None and package is not None:
        return
    if python is not None:
        found.append(f"{at}: an answer where Python fails ({python['class']}): {gave}")
        return
    if package is not None:
        found.append(f"{at}: a failure where Python answers: {package}")
        return
    if not (isinstance(expected, dict) and isinstance(gave, dict)):
        if expected != gave:
            found.append(f"{at} is {json.dumps(gave)}, where Python gives {json.dumps(expected)}")
        return
    for name, member in expected.items():
        under = f"{at}.{name}" if at else name
        if name in gave:
            differ(under, member, gave[name], found)
        else:
            found.append(f"{under}: nothing where Python gives {member}")
    for name in gave.keys() - expected.keys():
        found.append(f"{at + '.' if at else ''}{name}: {gave[name]} where Python gives none")


def every_case(
    replays: SmsReplays, kind: str, given: Any, named: dict[str, list[str]]
) -> tuple[dict[str, int], list[str]]:
    """Replays every case of the fixture of `kind`, `given` writing what the
    package gives of each: how many replay as Python or as `named` states,
    and what is wrong, case by case."""
    counts: Counter[str] = Counter()
    wrong: list[str] = []
    for case in replays.fixture(kind)["cases"]:
        found: list[str] = []
        differ("", case["expected"], given(replays, copy.deepcopy(case)), found)
        judged(case["name"], found, named, counts, wrong)
    return dict(counts), wrong


def judged(
    name: str,
    found: list[str],
    named: dict[str, list[str]],
    counts: Counter[str],
    wrong: list[str],
) -> None:
    """Counts the case `name` as Python or as named, or says what is wrong
    with it."""
    stated = named.get(name)
    if stated is None:
        if found:
            wrong.append(f"{name}: {'; '.join(found)}")
        counts["as Python"] += 1
        return
    as_stated = len(found) == len(stated) and all(
        difference.startswith(prefix) for difference, prefix in zip(found, stated, strict=True)
    )
    if not as_stated:
        wrong.append(f"{name}: named as {stated}, differs as {found}")
    counts["named"] += 1


async def every_send(replays: SmsReplays) -> tuple[dict[str, int], list[str]]:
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

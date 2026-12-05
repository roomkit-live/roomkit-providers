"""The replay of the Teams provider's recorded cases through the Python
package: what the package's ``BotFrameworkTeams`` asked Microsoft and gave,
what it kept in its store, what its signature check decided, and what its
readers and its configuration made of what they were given, and where that
differs from what RoomKit's own provider did.

A call that reaches Microsoft is replayed against a local fake that answers
with the case's exchanges, through the seam the native module keeps for
this replay: Entra's, the connector's and the published keys' requests sent
to the fake, the clock the capture's, the ids minted as the capture minted
them, the waits kept instead of taken.
"""

from __future__ import annotations

import asyncio
import base64
import copy
import json
from collections import Counter
from typing import Any
from urllib.parse import parse_qsl, urlsplit

from email_replay import Measures, _event
from fake_endpoint import Fake, Seen, Whole
from replay_cases import ROOT, reply_of
from roomkit.models.event import ChannelData
from roomkit_providers import _native
from roomkit_providers.teams import botframework
from roomkit_providers.teams.botframework import BotFrameworkTeams, TeamsConfig
from sms_replay import judged, secrets_of

FIXTURES = ROOT / "crates/roomkit-providers-teams/tests/fixtures"

# The capture's clock: 2026-01-01T00:00:00Z.
CLOCK = 1767225600.0

# The configuration's secret, and how a request names it.
KEY = "placeholder-not-a-key"

KEPT = ("authorization", "content-type", "accept")

# The calls given otherwise than Python, with the start of each difference,
# as the Rust replay names them: the fake refuses a connection by closing
# it once the request is read, an answer lost, which a POST is never sent
# again after; a transport's words are the port's; MSAL's instance
# discovery after a refused token is not asked.
NAMED_CALLS = {
    "the_connector_is_unreachable": ["result:", "asked:", "waits:"],
    "the_connector_is_reached_on_a_second_try": ["result:", "measures:", "asked:", "waits:"],
    "entra_s_token_endpoint_unreachable": ["result:", "asked:", "waits:"],
    "entra_s_configuration_unreachable": ["result:", "waits:"],
    "entra_refuses_the_secret": ["asked:"],
    "entra_refuses_without_a_description": ["asked:"],
}

# A silent answer is waited for 100 s or more, which only the Rust replay
# lets pass at once: those cases are its own.
SILENT_CALLS = {
    "the_connector_times_out",
    "entra_s_token_endpoint_times_out",
    "a_delete_tried_again_after_a_timeout_already_made",
    "a_second_delete_tried_again_after_a_timeout_already_made",
    "a_delete_retried_after_every_try_timed_out_already_made",
    "a_retry_reads_its_first_activity_alone_as_already_deleted",
}

# The signatures decided otherwise: ring refuses a key under 2048 bits.
NAMED_SIGNATURES = {"a_1024_bit_key": ["decided:"]}

# The classes of Python's packages the binding has not: what they raise
# crosses as a RuntimeError.
FOREIGN = {
    "DeserializationError",
    "ErrorResponseException",
    "ClientRequestError",
    "MsalServiceError",
}


def fixture(name: str) -> dict[str, Any]:
    return json.loads((FIXTURES / name).read_text(encoding="utf-8"))


def raised_form(error: BaseException) -> dict[str, Any]:
    """What a call raised, as the fixture writes Python's: its class, a
    foreign one standing for a RuntimeError, and its words."""
    return {"class": type(error).__name__, "message": str(error)}


def python_raised(error: dict[str, Any]) -> dict[str, Any]:
    """What Python raised, as the package raises it."""
    class_ = "RuntimeError" if error["class"] in FOREIGN else error["class"]
    return {"class": class_, "message": error["message"]}


def named(text: str) -> str:
    return text.replace(KEY, "<config key>")


def written(seen: Seen) -> dict[str, Any]:
    """A request the fake saw, as the fixture writes one."""
    headers = {name: seen.headers.get(name) for name in KEPT}
    headers = {name: None if value is None else named(value) for name, value in headers.items()}
    kind = seen.headers.get("content-type") or ""
    if not seen.body:
        body: Any = None
    elif kind.startswith("application/x-www-form-urlencoded"):
        pairs = parse_qsl(seen.body.decode(), keep_blank_values=True)
        body = {"form": [[name, named(value)] for name, value in pairs]}
    else:
        body = json.loads(seen.body)
    return {"method": seen.method, "path": seen.target, "headers": headers, "body": body}


def asked(request: dict[str, Any]) -> dict[str, Any]:
    """A request of the fixture, as `written` writes one."""
    url = urlsplit(request["url"])
    path = f"{url.path}?{url.query}" if url.query else url.path
    headers = {name: request["headers"].get(name) for name in KEPT}
    return {"method": request["method"], "path": path, "headers": headers, "body": request["body"]}


async def replay_call(case: dict[str, Any], fake: Fake) -> dict[str, Any]:
    """Replays the call `case`: what it gave or raised, what the store holds
    after, what was asked and what was waited."""
    provider = BotFrameworkTeams(TeamsConfig(**case["config"]))
    built = provider._config
    provider._native = _native._teams_replaying(
        "botframework", built.model_dump_json(), secrets_of(built), "127.0.0.1", fake.port, CLOCK
    )
    measures = Measures()
    provider._telemetry = measures  # type: ignore[attr-defined]
    fake.answer(*(reply_of(exchange["response"]) for exchange in case["exchanges"]))
    replayed: dict[str, Any] = {}
    try:
        replayed["result"] = await called(provider, case["call"], case["request"])
    except Exception as error:
        replayed["error"] = raised_form(error)
    if case["call"] == "teams_send":
        replayed["measures"] = measures.written
    replayed["stored"] = await provider.conversation_store.list_all()
    replayed["waits"] = provider._native._waits()
    await provider.close()
    await fake.served()
    replayed["asked"] = [written(seen) for seen in fake.seen]
    fake.seen.clear()
    return replayed


async def called(provider: BotFrameworkTeams, call: str, request: dict[str, Any]) -> Any:
    """The package's `call` of `request`, as the fixture writes what it
    gave."""
    if call == "teams_send":
        await provider.save_conversation_reference(request["received"])
        event = _event(request["content"])
        if request["thread_id"] is not None:
            event = event.model_copy(
                update={"channel_data": ChannelData(thread_id=request["thread_id"])}
            )
        result = await provider.send(event, request["to"])
        if request.get("twice"):
            result = await provider.send(event, request["to"])
        return result.model_dump(mode="json")
    if call == "teams_save_conversation_reference":
        await provider.save_conversation_reference(request["received"])
        return None
    if call == "teams_create_personal_conversation":
        return await provider.create_personal_conversation(
            request["service_url"], request["user_id"], tenant_id=request["tenant_id"]
        )
    if call == "teams_create_channel_conversation":
        return await provider.create_channel_conversation(
            request["service_url"], request["channel_id"], tenant_id=request["tenant_id"]
        )
    if call == "teams_get_member":
        member = await provider.get_member(request["received"], request["member_id"])
        return None if member is None else vars(member)
    if call == "teams_list_members":
        found = await provider.list_members(request["received"], max_count=request["max_count"])
        return [vars(member) for member in found]
    raise AssertionError(f"no call {call!r}")


def differences_of_a_call(case: dict[str, Any], replayed: dict[str, Any]) -> list[str]:
    """Where the replay of `case` differs from Python, each difference
    starting with what differs."""
    found: list[str] = []
    expected = case["expected"]
    if "error" in expected:
        python = python_raised(expected["error"])
        if replayed.get("error") != python:
            found.append(f"raised: {replayed.get('error')} where Python raised {python}")
    elif replayed.get("result") != expected.get("result"):
        found.append(f"result: {replayed.get('result')} where Python gave {expected.get('result')}")
    if "measures" in expected and replayed.get("measures") != expected["measures"]:
        found.append(
            f"measures: {replayed.get('measures')} where Python wrote {expected['measures']}"
        )
    if replayed["stored"] != expected["stored"]:
        found.append(f"stored: {replayed['stored']} where Python kept {expected['stored']}")
    python_asked = [asked(exchange["request"]) for exchange in case["exchanges"]]
    if replayed["asked"] != python_asked:
        found.append(f"asked: {replayed['asked']} where Python asked {python_asked}")
    waited = [exchange["wait"]["seconds"] for exchange in case["exchanges"] if "wait" in exchange]
    if replayed["waits"] != waited:
        found.append(f"waits: {replayed['waits']} where Python waited {waited}")
    return found


async def every_call() -> tuple[dict[str, int], list[str]]:
    """Replays every call on one fake: how many replay as Python or as named,
    and what is wrong, case by case."""
    counts: Counter[str] = Counter()
    wrong: list[str] = []
    async with Fake() as fake:
        for case in fixture("python_teams_cases.json")["cases"]:
            if case["name"] in SILENT_CALLS:
                continue
            replayed = await replay_call(copy.deepcopy(case), fake)
            found = differences_of_a_call(case, replayed)
            judged(case["name"], found, NAMED_CALLS, counts, wrong)
    return dict(counts), wrong


async def every_signature() -> tuple[dict[str, int], list[str]]:
    """Asks the package's ``verify_signature`` of every signature case, its
    documents served by a local fake in the order the check fetches them,
    its clock the case's: how many decide as Python or as named."""
    counts: Counter[str] = Counter()
    wrong: list[str] = []
    async with Fake() as fake:
        for case in fixture("python_teams_signature_cases.json")["cases"]:
            signed, expected = case["request"], case["expected"]
            provider = BotFrameworkTeams(TeamsConfig(**case["config"]))
            built = provider._config
            provider._native = _native._teams_replaying(
                "botframework",
                built.model_dump_json(),
                secrets_of(built),
                "127.0.0.1",
                fake.port,
                signed["now"],
            )
            documents = signed["documents"]
            fake.answer(
                *(
                    Whole(
                        200,
                        {"content-type": "application/json"},
                        json.dumps(documents[url]).encode(),
                    )
                    for url in expected.get("fetched", [])
                    if url in documents
                )
            )
            payload = signed["payload"]
            body = (
                payload["text"].encode()
                if "text" in payload
                else base64.b64decode(payload["base64"])
            )
            decided = await asyncio.to_thread(provider.verify_signature, body, signed["signature"])
            await fake.served()
            fake.seen.clear()
            found = []
            if decided != expected.get("result"):
                found.append(f"decided: {decided} where Python decided {expected.get('result')}")
            judged(case["name"], found, NAMED_SIGNATURES, counts, wrong)
    return dict(counts), wrong


def read(request: dict[str, Any]) -> dict[str, Any]:
    """What the package's reader the request names makes of its payload."""
    payload, reader = request["payload"], request["reader"]
    try:
        if reader == "parse_teams_webhook":
            messages = botframework.parse_teams_webhook(payload, request["channel_id"])
            return {"messages": [message.model_dump(mode="json") for message in messages]}
        if reader == "parse_teams_activity":
            return {"fields": botframework.parse_teams_activity(payload)}
        if reader == "is_bot_added":
            return {"added": botframework.is_bot_added(payload, request.get("bot_id"))}
        return {"reactions": botframework.parse_teams_reactions(payload)}
    except Exception as error:
        return {"error": raised_form(error)}


def every_activity() -> tuple[dict[str, int], list[str]]:
    """Reads every inbound case's activity: how many the package reads as
    Python does; a case Python refused is refused, whatever its words."""
    counts: Counter[str] = Counter()
    wrong: list[str] = []
    for case in fixture("python_teams_inbound_cases.json")["cases"]:
        given, expected = read(case["request"]), case["expected"]
        same = ("error" in given) if "error" in expected else given == expected
        judged(
            case["name"],
            [] if same else [f"read: {given} where Python read {expected}"],
            {},
            counts,
            wrong,
        )
    return dict(counts), wrong


def every_configuration() -> tuple[dict[str, int], list[str]]:
    """Builds every configuration case: what the package's ``TeamsConfig``
    keeps, as its JSON form writes it, or the words it refuses in."""
    counts: Counter[str] = Counter()
    wrong: list[str] = []
    for case in fixture("python_teams_config_cases.json")["cases"]:
        expected = case["expected"]
        try:
            given: dict[str, Any] = {
                "written": TeamsConfig(**case["config"]).model_dump(mode="json")
            }
        except Exception as error:
            errors = getattr(error, "errors", None)
            given = {"msg": errors()[0]["msg"] if errors else str(error)}
        python = (
            {"written": expected["written"]}
            if "written" in expected
            else {"msg": expected["error"]["msg"]}
        )
        same = given == python
        judged(
            case["name"],
            [] if same else [f"built: {given} where Python built {python}"],
            {},
            counts,
            wrong,
        )
    return dict(counts), wrong

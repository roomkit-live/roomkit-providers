"""What the generators of the RCS providers' cases share, beyond what the SMS
providers' share (``sms_capture``): the request of a send and of a check of a
number's capability, how a case of either runs, and the notes of the
fixtures.

Each vendor's generator writes three fixtures from three tables of cases: what
the provider sends and answers (``<vendor>_rcs_cases.py``), what its
``verify_signature`` decides (``<vendor>_rcs_signature_cases.py``), and what
its parser makes of a webhook (``<vendor>_rcs_inbound_cases.py``).
"""

from __future__ import annotations

from collections.abc import Callable
from typing import Any

import httpx2
from roomkit.providers.rcs import RCSProvider
from sms_capture import TO, sent, text
from wire_capture import Case, Wire, rcs_case

# The channel a parsed message is said to come from.
CHANNEL = "rcs-main"


def message(
    content: dict[str, Any] | None = None, to: str = TO, fallback: Any = True
) -> dict[str, Any]:
    """What a channel hands the provider's ``send``: the content of the
    event, the recipient, and the fallback setting (``RCSChannel``'s
    ``fallback``, on by default)."""
    content = content if content is not None else text("Your order has shipped.")
    return {"content": content, "to": to, "fallback": fallback}


def capability(phone_number: str = TO) -> dict[str, Any]:
    """What ``check_capability`` is asked about."""
    return {"phone_number": phone_number}


async def send_run(
    case: Case, construct: Callable[[dict[str, Any]], RCSProvider]
) -> dict[str, Any]:
    """One case of a send or of a check of capability, as the fixture writes
    it: the provider ``construct`` builds of the case's configuration."""
    wire = Wire(case.name, case.replies, sent, http=httpx2)
    return await rcs_case(case, wire, lambda: construct(case.config))


def send_notes(config: str, variables: str, body: str) -> dict[str, str]:
    """The notes of a send fixture: ``config`` names the configuration's
    class, ``variables`` the prefix of the environment variables removed,
    ``body`` what the body of a request is written as."""
    return {
        "environment": f"Every {variables}* variable of the environment is removed before a "
        "case runs.",
        "config": f"The keyword arguments of {config}. Every secret is a placeholder.",
        "request": (
            "For a case whose call is rcs_send, what the channel hands send(event, to, "
            "fallback): the content of the event the room delivers (an agent's message in "
            "room-1), the recipient, and the fallback setting. For one whose call is "
            "rcs_check_capability, the phone_number check_capability is asked about."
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
            "result is the RCSDeliveryResult send returned, dumped as JSON, or the boolean "
            "check_capability answered; error is what it raised, or what the configuration "
            "raised before any provider was built. measures are the measures the call wrote "
            "on the telemetry it was handed: name, unit and attributes, the value (a "
            "duration) left out."
        ),
    }


INBOUND_NOTES = {
    "request": (
        "payload is the webhook's body as the application decoded it, a JSON object; "
        "channel_id is the channel the message is said to come from; the other members are "
        "the parser's other keyword arguments."
    ),
    "message": "message is the InboundMessage the parser gave, dumped as JSON.",
    "error": (
        "error is what the parser raised. No port reproduces Python's classes: a replay "
        "compares that it failed, and its words where it chooses to."
    ),
}

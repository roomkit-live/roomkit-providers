"""Telnyx's RCS provider, on its Messages API.

    from roomkit.channels import RCSChannel
    from roomkit_providers.rcs.telnyx import TelnyxRCS, TelnyxRCSConfig

    config = TelnyxRCSConfig(api_key=..., agent_id=...)
    channel = RCSChannel("rcs", provider=TelnyxRCS(config, public_key=...))

``TelnyxRCS`` is a RoomKit ``RCSProvider``: it takes the place of RoomKit's
own ``TelnyxRCSProvider``. ``parse_telnyx_rcs_webhook`` reads a webhook as
RoomKit's function of the same name.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

from pydantic import SecretStr

from ._config import Config
from ._provider import Provider, webhook_reader

__all__ = ["TelnyxRCS", "TelnyxRCSConfig", "parse_telnyx_rcs_webhook"]


class TelnyxRCSConfig(
    Config,
    vendor="telnyx",
    stands_for="roomkit.providers.telnyx.TelnyxRCSConfig",
    rewritten=("api_base_url",),
    urls=("api_base_url",),
):
    """What a Telnyx RCS provider is configured with: RoomKit's
    ``TelnyxRCSConfig``.

    Attributes:
        api_key: The key, sent as a bearer token.
        agent_id: The RCS agent every message is sent as: the provider's
            sender, and where a number's capability is asked.
        messaging_profile_id: The messaging profile a message is sent
            under, when it names one.
        timeout: The time, in seconds, an answer may take.
        connect_timeout: The time, in seconds, a connection may take.
        api_base_url: The API's host, without its trailing slashes; another
            one (a local fake under test) must be HTTPS, or HTTP on this
            machine only: the key rides every request.

    ``repr`` never shows the key.
    """

    api_key: SecretStr
    agent_id: str
    messaging_profile_id: str | None = None
    timeout: float = 10.0
    connect_timeout: float = 5.0
    api_base_url: str = "https://api.telnyx.com"


if TYPE_CHECKING:
    from roomkit.providers.telnyx import TelnyxRCSConfig as RoomKitTelnyxRCSConfig

    _Accepted = TelnyxRCSConfig | RoomKitTelnyxRCSConfig
else:
    _Accepted = TelnyxRCSConfig


class TelnyxRCS(
    Provider[_Accepted],
    config=TelnyxRCSConfig,
    keys=("public_key=None",),
    verify=("*", "tolerance_seconds=300"),
):
    """Telnyx, as a RoomKit RCS provider: a text and its pictures sent as
    the configuration's agent, over RCS alone where the send allows no
    fallback to SMS, the channel that carried it read off Telnyx's answer;
    a refusal and a request that got no answer are a failed result in
    RoomKit's words. Its ``check_capability`` asks Telnyx whether a number
    takes RCS; its ``verify_signature`` checks a webhook's Ed25519
    signature with the ``public_key`` the provider is built with, its
    timestamp within ``tolerance_seconds`` of the clock.

    ``config`` is this module's ``TelnyxRCSConfig``, or RoomKit's own, for a
    host that moves from RoomKit's ``TelnyxRCSProvider``. It is read once,
    when the provider is built.
    """


parse_telnyx_rcs_webhook = webhook_reader("telnyx", "*", "strict=True")

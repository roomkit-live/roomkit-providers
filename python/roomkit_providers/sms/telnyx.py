"""Telnyx's SMS provider, on its Messages API.

    from roomkit.channels import SMSChannel
    from roomkit_providers.sms.telnyx import TelnyxConfig, TelnyxSMS

    config = TelnyxConfig(api_key=..., from_number=...)
    channel = SMSChannel("sms", provider=TelnyxSMS(config, public_key=...))

``TelnyxSMS`` is a RoomKit ``SMSProvider``: it takes the place of RoomKit's
own ``TelnyxSMSProvider``. ``parse_telnyx_webhook`` and
``extract_telnyx_meta`` read a webhook as RoomKit's functions of the same
names.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

from pydantic import SecretStr

from ._config import Config
from ._provider import Provider, webhook_meta_reader, webhook_reader

__all__ = ["TelnyxConfig", "TelnyxSMS", "extract_telnyx_meta", "parse_telnyx_webhook"]


class TelnyxConfig(
    Config,
    vendor="telnyx",
    stands_for="roomkit.providers.telnyx.TelnyxConfig",
    rewritten=("api_base_url",),
    urls=("api_base_url",),
):
    """What a Telnyx provider is configured with: RoomKit's
    ``TelnyxConfig``.

    Attributes:
        api_key: The key, sent as a bearer token.
        from_number: The number a message is sent from when its send names
            none.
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
    from_number: str
    messaging_profile_id: str | None = None
    timeout: float = 10.0
    connect_timeout: float = 5.0
    api_base_url: str = "https://api.telnyx.com"


if TYPE_CHECKING:
    from roomkit.providers.telnyx import TelnyxConfig as RoomKitTelnyxConfig

    _Accepted = TelnyxConfig | RoomKitTelnyxConfig
else:
    _Accepted = TelnyxConfig


class TelnyxSMS(
    Provider[_Accepted],
    config=TelnyxConfig,
    keys=("public_key=None",),
    verify=("*", "tolerance_seconds=300"),
):
    """Telnyx, as a RoomKit SMS provider: a text and its pictures sent from
    the channel's sender else the configuration's; a refusal and a request
    that got no answer are a failed result in RoomKit's words. Its
    ``verify_signature`` checks a webhook's Ed25519 signature with the
    ``public_key`` the provider is built with, its timestamp within
    ``tolerance_seconds`` of the clock.

    ``config`` is this module's ``TelnyxConfig``, or RoomKit's own, for a host
    that moves from RoomKit's ``TelnyxSMSProvider``. It is read once, when the
    provider is built.
    """


parse_telnyx_webhook = webhook_reader("telnyx", "*", "strict=True")
extract_telnyx_meta = webhook_meta_reader("telnyx")

"""Twilio's RCS provider, on its Messages API.

    from roomkit.channels import RCSChannel
    from roomkit_providers.rcs.twilio import TwilioRCS, TwilioRCSConfig

    config = TwilioRCSConfig(account_sid=..., auth_token=..., messaging_service_sid=...)
    channel = RCSChannel("rcs", provider=TwilioRCS(config))

``TwilioRCS`` is a RoomKit ``RCSProvider``: it takes the place of RoomKit's
own ``TwilioRCSProvider``. ``parse_twilio_rcs_webhook`` reads a webhook as
RoomKit's function of the same name.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

from pydantic import SecretStr

from ._config import Config
from ._provider import Provider, webhook_reader

__all__ = ["TwilioRCS", "TwilioRCSConfig", "parse_twilio_rcs_webhook"]


class TwilioRCSConfig(
    Config,
    vendor="twilio",
    stands_for="roomkit.providers.twilio.TwilioRCSConfig",
    rewritten=("api_base_url",),
    urls=("api_base_url",),
    key="auth_token",
):
    """What a Twilio RCS provider is configured with: RoomKit's
    ``TwilioRCSConfig``.

    Attributes:
        account_sid: The account, which names the endpoint.
        auth_token: The account's token, sent with the account as Basic
            credentials, and the key of a webhook's signature.
        messaging_service_sid: The RCS-enabled messaging service every
            message is sent through: the provider's sender.
        timeout: The time, in seconds, an answer may take.
        connect_timeout: The time, in seconds, a connection may take.
        api_base_url: The API's host, without its trailing slashes; another
            one (a local fake under test) must be HTTPS, or HTTP on this
            machine only: the token rides every request.

    ``repr`` never shows the token.
    """

    account_sid: str
    auth_token: SecretStr
    messaging_service_sid: str
    timeout: float = 10.0
    connect_timeout: float = 5.0
    api_base_url: str = "https://api.twilio.com"

    @property
    def api_url(self) -> str:
        return f"{self.api_base_url}/2010-04-01/Accounts/{self.account_sid}/Messages.json"


if TYPE_CHECKING:
    from roomkit.providers.twilio import TwilioRCSConfig as RoomKitTwilioRCSConfig

    _Accepted = TwilioRCSConfig | RoomKitTwilioRCSConfig
else:
    _Accepted = TwilioRCSConfig


class TwilioRCS(
    Provider[_Accepted],
    config=TwilioRCSConfig,
    verify=("url=None",),
):
    """Twilio, as a RoomKit RCS provider: a text, and up to ten pictures,
    sent through the configuration's messaging service, to the recipient
    over RCS alone where the send allows no fallback to SMS; a refusal and a
    request that got no answer are a failed result in RoomKit's words. Its
    ``verify_signature`` checks a webhook's signature told the ``url``
    Twilio called.

    ``config`` is this module's ``TwilioRCSConfig``, or RoomKit's own, for a
    host that moves from RoomKit's ``TwilioRCSProvider``. It is read once,
    when the provider is built.
    """


parse_twilio_rcs_webhook = webhook_reader("twilio")

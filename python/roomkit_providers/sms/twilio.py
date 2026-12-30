"""Twilio's SMS provider, on its Messages API.

    from roomkit.channels import SMSChannel
    from roomkit_providers.sms.twilio import TwilioConfig, TwilioSMS

    config = TwilioConfig(account_sid=..., auth_token=..., from_number=...)
    channel = SMSChannel("sms", provider=TwilioSMS(config))

``TwilioSMS`` is a RoomKit ``SMSProvider``: it takes the place of RoomKit's
own ``TwilioSMSProvider``. ``parse_twilio_webhook`` and
``extract_twilio_meta`` read a webhook as RoomKit's functions of the same
names.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

from pydantic import SecretStr

from ._config import Config
from ._provider import Provider, webhook_meta_reader, webhook_reader

__all__ = ["TwilioConfig", "TwilioSMS", "extract_twilio_meta", "parse_twilio_webhook"]


class TwilioConfig(
    Config,
    vendor="twilio",
    stands_for="roomkit.providers.twilio.TwilioConfig",
    rewritten=("api_base_url",),
    urls=("api_base_url",),
    key="auth_token",
):
    """What a Twilio provider is configured with: RoomKit's
    ``TwilioConfig``.

    Attributes:
        account_sid: The account, which names the endpoint.
        auth_token: The account's token, sent with the account as Basic
            credentials, and the key of a webhook's signature.
        from_number: The number a message is sent from when its send names
            none.
        messaging_service_sid: The messaging service a message is sent
            through, in place of the sender, when it names one.
        timeout: The time, in seconds, an answer may take.
        connect_timeout: The time, in seconds, a connection may take.
        api_base_url: The API's host, without its trailing slashes; another
            one (a local fake under test) must be HTTPS, or HTTP on this
            machine only: the token rides every request.

    ``repr`` never shows the token.
    """

    account_sid: str
    auth_token: SecretStr
    from_number: str
    messaging_service_sid: str | None = None
    timeout: float = 10.0
    connect_timeout: float = 5.0
    api_base_url: str = "https://api.twilio.com"

    @property
    def api_url(self) -> str:
        return f"{self.api_base_url}/2010-04-01/Accounts/{self.account_sid}/Messages.json"


if TYPE_CHECKING:
    from roomkit.providers.twilio import TwilioConfig as RoomKitTwilioConfig

    _Accepted = TwilioConfig | RoomKitTwilioConfig
else:
    _Accepted = TwilioConfig


class TwilioSMS(Provider[_Accepted], config=TwilioConfig, verify=("url=None",)):
    """Twilio, as a RoomKit SMS provider: a text, and up to ten pictures, sent
    from the channel's sender else the configuration's, or through its
    messaging service; a refusal and a request that got no answer are a
    failed result in RoomKit's words. Its ``verify_signature`` checks a
    webhook's signature told the ``url`` Twilio called.

    ``config`` is this module's ``TwilioConfig``, or RoomKit's own, for a host
    that moves from RoomKit's ``TwilioSMSProvider``. It is read once, when the
    provider is built.
    """


parse_twilio_webhook = webhook_reader("twilio")
extract_twilio_meta = webhook_meta_reader("twilio")

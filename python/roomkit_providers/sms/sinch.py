"""Sinch's SMS provider, on its XMS batches API.

    from roomkit.channels import SMSChannel
    from roomkit_providers.sms.sinch import SinchConfig, SinchSMS

    config = SinchConfig(service_plan_id=..., api_token=..., from_number=...)
    channel = SMSChannel("sms", provider=SinchSMS(config))

``SinchSMS`` is a RoomKit ``SMSProvider``: it takes the place of RoomKit's
own ``SinchSMSProvider``. ``parse_sinch_webhook`` and ``extract_sinch_meta``
read a webhook as RoomKit's functions of the same names.
"""

from __future__ import annotations

from typing import TYPE_CHECKING, Literal

from pydantic import SecretStr

from ._config import Config
from ._provider import Provider, webhook_meta_reader, webhook_reader

__all__ = ["SinchConfig", "SinchSMS", "extract_sinch_meta", "parse_sinch_webhook"]


class SinchConfig(
    Config,
    vendor="sinch",
    stands_for="roomkit.providers.sinch.SinchConfig",
    rewritten=("api_base_url",),
    urls=("api_base_url",),
    key="api_token",
):
    """What a Sinch provider is configured with: RoomKit's ``SinchConfig``.

    Attributes:
        service_plan_id: The service plan, which names the endpoint.
        api_token: The token, sent as a bearer token.
        from_number: The number a message is sent from when its send names
            none.
        region: The region whose host the requests go to.
        webhook_secret: The key of a webhook's signature; with none, a
            signature cannot be checked.
        timeout: The time, in seconds, an answer may take.
        connect_timeout: The time, in seconds, a connection may take.
        api_base_url: The API's host, the region's unless given, without its
            trailing slashes; another one (a local fake under test) must be
            HTTPS, or HTTP on this machine only: the token rides every
            request.

    ``repr`` never shows the token or the webhook's secret.
    """

    service_plan_id: str
    api_token: SecretStr
    from_number: str
    region: Literal["us", "eu", "au", "br", "ca"] = "us"
    webhook_secret: SecretStr | None = None
    timeout: float = 10.0
    connect_timeout: float = 5.0
    api_base_url: str | None = None

    @property
    def api_url(self) -> str:
        host = self.api_base_url or f"https://{self.region}.sms.api.sinch.com"
        return f"{host}/xms/v1/{self.service_plan_id}/batches"


if TYPE_CHECKING:
    from roomkit.providers.sinch import SinchConfig as RoomKitSinchConfig

    _Accepted = SinchConfig | RoomKitSinchConfig
else:
    _Accepted = SinchConfig


class SinchSMS(Provider[_Accepted], config=SinchConfig):
    """Sinch, as a RoomKit SMS provider: a text, or pictures with their
    caption as an MMS, sent from the channel's sender else the
    configuration's; a refusal and a request that got no answer are a
    failed result in RoomKit's words. Its ``verify_signature`` checks a
    webhook's signature with the configuration's ``webhook_secret``.

    ``config`` is this module's ``SinchConfig``, or RoomKit's own, for a host
    that moves from RoomKit's ``SinchSMSProvider``. It is read once, when the
    provider is built.
    """


parse_sinch_webhook = webhook_reader("sinch")
extract_sinch_meta = webhook_meta_reader("sinch")
